//! Virtual memory system.
//! Uses 3-level page tables (RISC-V Sv39 mode), each 4Kb long. Does not support megapages and gigapages.

// TODO: wrapper types that indicate level of page table/page entry
// TODO: rust-ify PageTable and PageTableEntry structs so that a relationship between them exists, so that we can free them/etc as we would other, normal data structures

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use crate::exec::{context_switch::Trapframe, Process};
use crate::memory::{phys, PhysicalAddress, VirtualAddress, PAGE_SIZE, PPN, VPN};
use crate::platform::QemuVirtMachine::{
    self, map_mmio_addr, map_physical_addr, KERNEL_STACK_VIRT_ADDR, TRAPFRAME_VIRT_ADDR,
};
use crate::riscv::s_csr;

pub use super::paging::{AccessControl, Permissions};
use super::paging::{PageTable, PageTableEntry, RawPageTable, RawPageTableEntry};

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    PageError(phys::AllocationError),
}
impl From<phys::AllocationError> for AllocationError {
    fn from(phys_error: phys::AllocationError) -> Self {
        AllocationError::PageError(phys_error)
    }
}

/// Sets up kernel's page table and mappings, should only be done once
pub fn init() {
    assert!(
        core::mem::size_of::<RawPageTable>() == PAGE_SIZE,
        "vm: page table size is not what was expected"
    );
    assert!(
        core::mem::size_of::<RawPageTableEntry>() == 8,
        "vm: page table entry size is not what was expected"
    );

    let kernel_page_table = KernelRootPageTable::init();
    unsafe {
        KERNEL_ROOT_PAGE_TABLE.write(kernel_page_table);
    }
}

/// Configures current hart to enable kernel page table mapping
pub fn init_hart() {
    activate_kernel_page_table();
}

#[inline]
pub fn activate_kernel_page_table() {
    let satp = s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        0,
        get_kernel_page_table().page_table.ppn().value(),
    );
    s_csr::set_satp(satp);
}

#[inline]
pub fn activate_process_page_table(proc: &Process) {
    let satp = s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        // TODO: pid (`u64`) might be larger than `asid`, should handle this somehow
        proc.pid.as_u64(),
        proc.page_table_ppn().value(),
    );
    s_csr::set_satp(satp);
}

pub fn has_mapped_kernel() -> bool {
    // FIXME: might be a bit fragile?
    // whether satp has been activated or not is ultimately hart state, so it can't just be `static`
    // if this starts to affect performance, the alternative is to always add the offset, and only start using any IO devices (like the console)
    // only after paging has been enabled (probably less optimal, though)
    s_csr::satp().mode() != s_csr::SatpMode::Bare
}

pub struct KernelRootPageTable {
    page_table: RootPageTable,
}
impl KernelRootPageTable {
    fn init() -> KernelRootPageTable {
        let page = phys::zalloc().expect("vm: failed to allocate a page for kernel");
        let mut kern_table = RootPageTable::from_physical_page(page);

        // TODO: move set up of these mappings to `platform`, maybe?
        // Map memory-mapped IO devices to the very high virtual addresses
        // - UART registers (read & write)
        kern_table
            .map_many_pages(
                map_mmio_addr(QemuVirtMachine::UART0).vpn(),
                QemuVirtMachine::UART0.ppn(),
                1,
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map UART region for the kernel");

        // - PLIC registers (read & write)
        kern_table
            .map_many_pages(
                map_mmio_addr(QemuVirtMachine::PLIC).vpn(),
                QemuVirtMachine::PLIC.ppn(),
                1024,
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map PLIC region for the kernel");

        // Direct-map kernel code, data, and actual physical memory
        // - kernel text & executable (read & exec)
        kern_table
            .map_many_pages(
                map_physical_addr(QemuVirtMachine::KERNEL_START).vpn(),
                QemuVirtMachine::KERNEL_START.ppn(),
                pages_between(QemuVirtMachine::KERNEL_START, QemuVirtMachine::TEXT_END()),
                Permissions::ReadExecute,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map kernel executable region for the kernel");

        // - the rest of the physical memory that we'll be using (read & write)
        kern_table
            .map_many_pages(
                map_physical_addr(QemuVirtMachine::TEXT_END()).vpn(),
                QemuVirtMachine::TEXT_END().ppn(),
                pages_between(QemuVirtMachine::TEXT_END(), QemuVirtMachine::HEAP_END()),
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map rest of physical memory region for the kernel");

        // TODO: other mappings? (other devices, kernel stack for each process, etc)

        KernelRootPageTable {
            page_table: kern_table,
        }
    }
}

struct ProcessPageTable {
    page_table: RootPageTable,
}
impl ProcessPageTable {
    /// Creates a page table for user process and maps kernel into upper half of process address space
    fn init() -> Option<ProcessPageTable> {
        let page_table_frame = phys::zalloc().ok()?;
        let page_table = RootPageTable::from_physical_page(page_table_frame);
        let mut process_page_table = ProcessPageTable { page_table };
        process_page_table.map_kernel_in_process_address_space();
        Some(process_page_table)
    }

    /// Adds mapping of kernel virtual addresses inside process address space, accessible only by supervisor mode
    fn map_kernel_in_process_address_space(&mut self) {
        let kernel_page_table = get_kernel_page_table();
        // start with 1; 0 is the only root-level entry that will be used by user process anyway
        for i in 1..512 {
            *self.page_table.page_table.nth(i).bits() =
                *kernel_page_table.page_table.page_table.nth(i).bits();
        }
    }

    fn map_page(
        &mut self,
        vpn: VPN,
        ppn: PPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<(), AllocationError> {
        self.page_table
            .map_page(vpn, ppn, permissions, access_control)
    }

    fn create_page(
        &mut self,
        vpn: VPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<phys::PhysicalPage, AllocationError> {
        let page = phys::zalloc()?;
        self.page_table
            .map_page(vpn, page.ppn(), permissions, access_control)?;
        Ok(page)
    }

    #[inline]
    fn virt_to_phys_addr(&self, virt_addr: VirtualAddress) -> Option<PhysicalAddress> {
        self.page_table.virt_to_phys_addr(virt_addr)
    }

    #[inline]
    fn ppn(&self) -> PPN {
        self.page_table.ppn()
    }
}
impl Drop for ProcessPageTable {
    /// Deletes process data pages and page table pages
    fn drop(&mut self) {
        // Since the kernel is mapped into all process by adding entries that point to the same kernel page sub-tables, we do not want to delete these
        // Entries 1..512 are for kernel, so we only want to recursively drop everything from the 0th top-level entry
        self.page_table.unmap_vpn2(0);
        // Free the root page table frame itself
        phys::free(self.page_table.root_physical_page());
    }
}

/// Represents a segment of process address space
struct MemorySegment {
    start_vpn: VPN,
    pages: usize,
}
impl MemorySegment {
    #[inline]
    fn start_virt_addr(&self) -> VirtualAddress {
        self.start_vpn.to_address()
    }

    #[inline]
    fn end_virt_addr(&self) -> VirtualAddress {
        self.start_vpn
            .to_address()
            .offset_by(PAGE_SIZE * self.pages - 1)
    }
}

const CODE_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x2000_0000);
const STACK_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x3000_0000);
pub struct ProcessVirtualMemory {
    page_table: ProcessPageTable,
    code_segment: MemorySegment,
    stack_segment: MemorySegment,
    kernel_stack_segment: MemorySegment,
    trapframe: *mut Trapframe,
}
impl ProcessVirtualMemory {
    /// Initializes the address space for a process by:
    /// - allocating and mapping a program stack page
    /// - allocating and mapping a program code page
    /// - allocating and mapping a trapframe page
    /// - allocating and mapping a kernel stack page
    /// - mapping kernel space into upper half of process address space
    /// - initializes `sp` and `pc` of the trapframe
    pub fn init() -> Option<ProcessVirtualMemory> {
        // TODO: support arbitrary program length
        // TODO: support customizable stack length
        // TODO: free any allocated pages on initialization error
        // TODO: guard pages around process and kernel stacks?

        let mut page_table = ProcessPageTable::init()?;

        // code page
        page_table
            .create_page(
                CODE_START_VIRT_ADDR.vpn(),
                Permissions::ReadExecute,
                AccessControl::UserAccessible,
            )
            .ok()?;
        let code_segment = MemorySegment {
            start_vpn: CODE_START_VIRT_ADDR.vpn(),
            pages: 1,
        };

        // stack page
        page_table
            .create_page(
                STACK_START_VIRT_ADDR.vpn(),
                Permissions::ReadWrite,
                AccessControl::UserAccessible,
            )
            .ok()?;
        let stack_segment = MemorySegment {
            start_vpn: STACK_START_VIRT_ADDR.vpn(),
            pages: 1,
        };

        // trapframe
        let trapframe_phys_page = page_table
            .create_page(
                TRAPFRAME_VIRT_ADDR.vpn(),
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .ok()?;

        // kernel thread stack
        page_table
            .create_page(
                KERNEL_STACK_VIRT_ADDR.vpn(),
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("could not map process's kernel thread stack page");
        let kernel_stack_segment = MemorySegment {
            start_vpn: KERNEL_STACK_VIRT_ADDR.vpn(),
            pages: 1,
        };

        let memory = ProcessVirtualMemory {
            page_table: page_table,
            code_segment,
            stack_segment,
            kernel_stack_segment,
            trapframe: trapframe_phys_page.as_byte_ptr_mut().cast::<Trapframe>(),
        };

        // init trapframe
        let trapframe = memory.trapframe_ptr();
        unsafe {
            (*trapframe).pc = memory.code_start_virt_addr().as_usize();
            (*trapframe).sp = memory.stack_start_virt_addr().as_usize();
        }

        Some(memory)
    }

    pub fn load_program_code(&mut self, program_start_addr: PhysicalAddress, program_lenth: usize) {
        assert!(program_lenth <= PAGE_SIZE); // FIXME once multiple code pages are supported
        let code_phys_addr = self
            .page_table
            .virt_to_phys_addr(self.code_segment.start_virt_addr())
            .expect("could not resolve code physical page");
        unsafe {
            core::ptr::copy(
                program_start_addr.as_byte_ptr_mut(),
                code_phys_addr.as_byte_ptr_mut(),
                program_lenth,
            );
        }
    }

    #[inline]
    pub fn page_table_ppn(&self) -> PPN {
        self.page_table.ppn()
    }

    #[inline]
    pub fn code_start_virt_addr(&self) -> VirtualAddress {
        self.code_segment.start_virt_addr()
    }

    /// returns the address of the logical start of the stack, which is the physical end of the stack, since stack grows downwards
    #[inline]
    pub fn stack_start_virt_addr(&self) -> VirtualAddress {
        self.stack_segment.end_virt_addr()
    }

    /// returns the address of the logical start of the kernel thread stack, which is the physical end of the stack, since stack grows downwards
    #[inline]
    pub fn kernel_stack_start_virt_addr(&self) -> VirtualAddress {
        self.kernel_stack_segment.end_virt_addr()
    }

    #[inline]
    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        self.trapframe
    }
}

/// Adds mapping of kernel virtual addresses inside process address space, accessible only by supervisor mode
fn map_kernel_in_process_address_space(process_page_table: &mut RootPageTable) {
    let kernel_page_table = get_kernel_page_table();
    // start with 1; 0 is the only root-level entry that will be used by user process anyway
    for i in 1..511 {
        *process_page_table.page_table.nth(i).bits() =
            *kernel_page_table.page_table.page_table.nth(i).bits();
    }
}

static mut KERNEL_ROOT_PAGE_TABLE: MaybeUninit<KernelRootPageTable> = MaybeUninit::uninit();
#[inline]
fn get_kernel_page_table() -> &'static mut KernelRootPageTable {
    unsafe { KERNEL_ROOT_PAGE_TABLE.assume_init_mut() }
}

fn pages_between(from: PhysicalAddress, to: PhysicalAddress) -> usize {
    if !from.is_aligned(PAGE_SIZE) || !to.is_aligned(PAGE_SIZE) {
        panic!("vm: cannot compute page size difference between unaligned addresses");
    }
    (to - from) / PAGE_SIZE
}

// TODO: maybe separate structure for kernel and process page tables?

/// Level-2 (root) page table
///
/// Its methods only make sense at the root table level.
/// Only this struct is exposed outside of `vm` module
#[repr(transparent)]
struct RootPageTable {
    page_table: PageTable,
    _physical_page: PhantomData<phys::PhysicalPage>,
}
impl RootPageTable {
    /// Initializes a page table from a given page by zeroing its contents
    pub fn from_physical_page(mut phys_page: phys::PhysicalPage) -> RootPageTable {
        phys_page.zero();
        RootPageTable {
            page_table: PageTable::from_physical_page(&phys_page),
            _physical_page: PhantomData,
        }
    }

    #[inline]
    pub fn ppn(&self) -> PPN {
        self.page_table.ppn()
    }

    /// Creates a single map mapping from `virt_addr` to `phys_addr` using `root` page table (allocated with `phys::alloc`).
    /// Both `virt_addr` and `phys_addr` need to be PAGE_SIZE-aligned
    pub fn map_page(
        &mut self,
        vpn: VPN,
        ppn: PPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<(), AllocationError> {
        let mut level1_table = RootPageTable::create_subtable_for_vpn_segment_in_table(
            &mut self.page_table,
            vpn.index2() as usize,
        )?;
        let mut level0_table = RootPageTable::create_subtable_for_vpn_segment_in_table(
            &mut level1_table,
            vpn.index1() as usize,
        )?;
        RootPageTable::create_leaf_entry_for_vpn_segment(
            &mut level0_table,
            vpn.index0() as usize,
            ppn,
            permissions,
            access_control,
        );

        Ok(())
    }

    /// Creates `N` page mappings from `virt_addr .. virt_addr + N*PAGE_SIZE` to `phys_addr .. phys_addr + N*PAGE_SIZE`
    pub fn map_many_pages(
        &mut self,
        base_vpn: VPN,
        base_ppn: PPN,
        num_pages: usize,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<(), AllocationError> {
        for offset in 0..num_pages {
            let result = self.map_page(
                base_vpn.offset_by(offset),
                base_ppn.offset_by(offset),
                permissions,
                access_control,
            );
            if result.is_err() {
                return result;
            }
        }
        Ok(())
    }

    /// Free all page tables as well as memory pages, except for `root` (self)
    // FIXME: this will delete kernel page tables and data pages, need to be rewritten to take that into account
    // pub fn unmap_all(&mut self) {
    //     for mut level2_entry in self.page_table.valid_entries_iter_mut() {
    //         let level1_table = &mut level2_entry
    //             .pointed_to_page_table()
    //             .expect("could not find level 1 page table");

    //         for mut level1_entry in level1_table.valid_entries_iter_mut() {
    //             let level0_table = &mut level1_entry
    //                 .pointed_to_page_table()
    //                 .expect("could not find level 0 page table");

    //             for mut level0_entry in level0_table.valid_entries_iter_mut() {
    //                 RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level0_entry);
    //             }

    //             RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level1_entry);
    //         }

    //         RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level2_entry);
    //     }
    // }

    fn unmap_vpn2(&mut self, vpn2: usize) {
        let mut level2_entry = self.page_table.nth(vpn2);
        if level2_entry.valid() {
            let level1_table = &mut level2_entry
                .pointed_to_page_table()
                .expect("could not find level 1 page table");

            for mut level1_entry in level1_table.valid_entries_iter_mut() {
                let level0_table = &mut level1_entry
                    .pointed_to_page_table()
                    .expect("could not find level 0 page table");

                for mut level0_entry in level0_table.valid_entries_iter_mut() {
                    RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level0_entry);
                }

                RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level1_entry);
            }

            RootPageTable::invalidate_and_free_pointed_to_physical_page(&mut level2_entry)
        }
    }

    fn root_physical_page(&self) -> phys::PhysicalPage {
        phys::PhysicalPage::from_memory_start_ptr(self.page_table.ppn().to_page_start_ptr())
    }

    fn virt_page_number_to_phys_page_number(&self, vpn: VPN) -> Option<PPN> {
        // NOTE: this does not support leaf nodes at any level, only at level 0

        let level1_table = self
            .page_table
            .get_subtable_for_vpn_segment(vpn.index2() as usize)?;
        let level0_table = level1_table.get_subtable_for_vpn_segment(vpn.index1() as usize)?;
        let level0_entry = level0_table.vpn_segment_entry(vpn.index0() as usize);
        if !level0_entry.valid() || !level0_entry.is_leaf() {
            return None;
        }

        Some(level0_entry.ppn())
    }

    /// Resolves virtual address to physical address
    pub fn virt_to_phys_addr(&self, virt_addr: VirtualAddress) -> Option<PhysicalAddress> {
        let ppn = self.virt_page_number_to_phys_page_number(virt_addr.vpn())?;
        Some(PhysicalAddress::from_ppn_and_offset(
            ppn,
            virt_addr.offset(),
        ))
    }

    /// Init `n`th entry as a secondary-level page table (if not initialized already).
    /// Will mark the entry as valid and make it point to a new page containing the new table
    // TODO: refactor as a method, maybe? running into some issues with borrows when passing top-level page table here
    fn create_subtable_for_vpn_segment_in_table(
        table: &mut PageTable,
        vpn_segment: usize,
    ) -> Result<PageTable, phys::AllocationError> {
        let mut entry = table.vpn_segment_entry(vpn_segment);

        if entry.valid() {
            return Ok(entry
                .pointed_to_page_table()
                .expect("vm: cannot initialize subtable inside a valid leaf entry"));
        }

        // Allocate a new, clear page
        let page_res = phys::zalloc();
        if let Err(err) = page_res {
            return Err(err);
        }
        let page = page_res.unwrap();

        entry.set_next_level_page_table_pointer(page.ppn());

        Ok(entry.pointed_to_page_table().unwrap())
    }

    /// Free the physical page that this entry points to
    fn invalidate_and_free_pointed_to_physical_page(entry: &mut PageTableEntry) {
        // TODO: freeing pages containing page tables vs pages containing data should probably go through different flows, or otherwise reflect ownership better
        phys::free(
            entry
                .pointed_to_physical_page()
                .expect("cannot free pointed physical page of an invalid page table entry"),
        );
        entry.set_valid(false);
    }

    /// Init `n`th entry as an entry pointing to a data page (leaf entry).
    /// Does not allocate the data page, instead it expects to receive the allocated page reference (PPN) as an argument
    fn create_leaf_entry_for_vpn_segment(
        table: &mut PageTable,
        vpn_segment: usize,
        ppn: PPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> PageTableEntry {
        let mut entry = table.vpn_segment_entry(vpn_segment);

        entry.set_data_page_pointer(ppn, permissions, access_control);

        entry
    }
}

pub fn print_kernel_debug_info() {
    let root = &get_kernel_page_table().page_table;

    // FIXME: this can cause stack overflow
    println!("\npage table at: {:#x}", root.ppn().to_address());
    println!("- LEVEL 2");
    for (sub2_idx, sub2_entry) in root.page_table.iter().enumerate() {
        if !sub2_entry.valid() {
            continue;
        }
        let virt_space_2 = sub2_idx << (9 + 9 + 12);
        println!(
            "- virt {:#12x} -> frame {:#12x}",
            virt_space_2,
            sub2_entry.ppn().to_address()
        );

        println!(
            "-- LEVEL 1 (@ frame {:#12x})",
            sub2_entry.ppn().to_address()
        );
        for (sub1_idx, sub1_entry) in sub2_entry
            .pointed_to_page_table()
            .expect("could not find level 1 page table")
            .iter()
            .enumerate()
        {
            if !sub1_entry.valid() {
                continue;
            }
            let virt_space_1 = virt_space_2 + (sub1_idx << (9 + 12));
            println!(
                "-- virt {:#12x} {:#12x}",
                virt_space_1,
                sub1_entry.ppn().to_address()
            );

            println!(
                "--- LEVEL 0 (@ frame {:#12x})",
                sub1_entry.ppn().to_address()
            );
            for (sub0_idx, sub0_entry) in sub1_entry
                .pointed_to_page_table()
                .expect("could not find level 0 page table")
                .iter()
                .enumerate()
            {
                if !sub0_entry.valid() {
                    continue;
                }

                let virt_space_0 = virt_space_1 + (sub0_idx << 12);
                println!(
                    "--- virt {:#12x} -> phys {:#12x}",
                    virt_space_0,
                    sub1_entry.ppn().to_address()
                );
            }
        }
    }
    println!("\n");
}

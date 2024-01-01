//! Virtual memory system.
//! Uses 3-level page tables (RISC-V Sv39 mode), each 4Kb long. Does not support megapages and gigapages.

// TODO: wrapper types that indicate level of page table/page entry
// TODO: rust-ify PageTable and PageTableEntry structs so that a relationship between them exists, so that we can free them/etc as we would other, normal data structures
// TODO: large/huge pages can reduce the size of kernel mapping
// TODO: flush TLB cache when modifying process page tables? (each hart has its own cache though)

use core::marker::PhantomData;
use core::{ptr, slice};

use crate::arch::PAGE_SIZE;
use crate::exec::{context_switch::Trapframe, Process, ProcessId};
use crate::kernel::get_fdt_addr_and_sizd;
use crate::memory::{phys, PhysicalAddress, VirtualAddress, PPN, VPN};
use crate::platform::QemuVirtMachine::{
    self, map_mmio_addr, map_physical_addr, KERNEL_STACK_VIRT_ADDR, TRAPFRAME_PTR_VIRT_ADDR,
    WORKER_THREAD_STACK_VIRT_ADDR,
};
use crate::riscv::s_csr;
use crate::share::Global;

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

    let kernel_address_space = KernelAddressSpace::init();
    KERNEL_ADDRESS_SPACE.init(kernel_address_space);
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
        get_kernel_address_space().root_ppn().value(),
    );
    s_csr::set_satp(satp);
}

#[inline]
pub fn activate_process_page_table(proc: &Process) {
    let satp = s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        pid_to_vm_asid(proc.pid).0 as u64,
        proc.page_table_ppn().value(),
    );
    s_csr::set_satp(satp);
}

pub fn worker_thread_stack_start() -> VirtualAddress {
    get_kernel_address_space().worker_thread_stack_start_addr()
}

struct Asid(u16);
fn pid_to_vm_asid(pid: ProcessId) -> Asid {
    // TODO: pid (`u64`) might be larger than `asid` (`u16`), this should be handled somehow
    if pid.as_u64() >= u16::MAX as u64 {
        panic!("pid too large")
    }
    Asid(pid.as_u64() as u16)
}

pub fn has_mapped_kernel() -> bool {
    // FIXME: might be a bit fragile?
    // whether satp has been activated or not is ultimately hart state, so it can't just be `static`
    // if this starts to affect performance, the alternative is to always add the offset, and only start using any IO devices (like the console)
    // only after paging has been enabled (probably less optimal, though)
    s_csr::satp().mode() != s_csr::SatpMode::Bare
}

static KERNEL_ADDRESS_SPACE: Global<KernelAddressSpace> = Global::new(
    "kernel address space already initialized",
    "kernel address space not initialized",
);
#[inline]
fn get_kernel_address_space() -> &'static KernelAddressSpace {
    KERNEL_ADDRESS_SPACE.get()
}

/// Process and kernel address spaces are not supposed to cross over. This function returns level 2 indices of page entries that point to kernel subtables.
fn kernel_level2_indices() -> impl Iterator<Item = usize> {
    let kernel_address_space = get_kernel_address_space();
    (0..512).filter(|idx| kernel_address_space.address_space.root.nth(*idx).valid())
}
/// Process and kernel address spaces are not supposed to cross over. This function returns level 2 indices of page entries that do not point to kernel subtables.
fn non_kernel_level2_indices() -> impl Iterator<Item = usize> {
    let kernel_address_space = get_kernel_address_space();
    (0..512).filter(|idx| !kernel_address_space.address_space.root.nth(*idx).valid())
}

const WORKER_STACK_GUARD_PAGES: usize = 1;
const WORKER_STACK_PAGES: usize = 40; // FIXME: really, this shouldn't need to be as large
                                      // TODO: ^ panic when worker stack overflows. guard page is clearly not working?
                                      // caused by the fact that s-mode trap handler saves registers on stack...

pub struct KernelAddressSpace {
    address_space: AddressSpace,
    worker_stack: MemorySegment,
}
impl KernelAddressSpace {
    fn init() -> Self {
        let mut address_space =
            AddressSpace::new().expect("vm: failed to allocate a page for kernel vm");

        // TODO: move set up of these mappings to `platform`, maybe?
        // Map memory-mapped IO devices to the very high virtual addresses
        // - UART MMIO registers (read & write)
        address_space
            .map_many_pages(
                map_mmio_addr(QemuVirtMachine::UART0).vpn(),
                QemuVirtMachine::UART0.ppn(),
                1,
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map UART region for the kernel");

        // - PLIC MMIO registers (read & write)
        address_space
            .map_many_pages(
                map_mmio_addr(QemuVirtMachine::PLIC).vpn(),
                QemuVirtMachine::PLIC.ppn(),
                1024,
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map PLIC region for the kernel");

        // - VIRTIO MMIO registers (read & write)
        address_space
            .map_many_pages(
                map_mmio_addr(QemuVirtMachine::VIRTIO0).vpn(),
                QemuVirtMachine::VIRTIO0.ppn(),
                1,
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map VirtIO region for the kernel");

        // Direct-map kernel code, data, and actual physical memory
        // - kernel text & executable (read & exec)
        address_space
            .map_many_pages(
                map_physical_addr(QemuVirtMachine::KERNEL_START).vpn(),
                QemuVirtMachine::KERNEL_START.ppn(),
                pages_between(QemuVirtMachine::KERNEL_START, QemuVirtMachine::TEXT_END()),
                Permissions::ReadExecute,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map kernel executable region for the kernel");

        // TODO: guard pages around main thread & interrupt handler stacks

        // - the rest of the physical memory that we'll be using (read & write)
        address_space
            .map_many_pages(
                map_physical_addr(QemuVirtMachine::TEXT_END()).vpn(),
                QemuVirtMachine::TEXT_END().ppn(),
                pages_between(QemuVirtMachine::TEXT_END(), QemuVirtMachine::HEAP_END()),
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map rest of physical memory region for the kernel");

        // - device tree
        let (fdt_ptr, fdt_size) = get_fdt_addr_and_sizd();
        let fdt_start_addr = PhysicalAddress::new(fdt_ptr as usize);
        let fdt_pages = divide_and_round_up(fdt_size, PAGE_SIZE);
        address_space
            .map_many_pages(
                map_physical_addr(fdt_start_addr).vpn(),
                fdt_start_addr.ppn(),
                fdt_pages,
                Permissions::ReadOnly,
                AccessControl::SupervisorOnly,
            )
            .expect("vm: could not map FDT for the kernel");

        // TODO: other mappings? (other devices, kernel stack for each process, etc)

        // create stack pages for each hart's worker threads
        let mut worker_stack = MemorySegment {
            start_vpn: VPN::from_value(0),
            pages: 0,
        };
        {
            let phys_block = phys::alloc_block(WORKER_STACK_PAGES)
                .expect("vm: could not allocate worker stack pages");
            let base_vpn = WORKER_THREAD_STACK_VIRT_ADDR.vpn();
            let vpn = base_vpn.offset_by(WORKER_STACK_GUARD_PAGES);
            address_space
                .map_many_pages(
                    vpn,
                    phys_block.addr().ppn(),
                    WORKER_STACK_PAGES,
                    Permissions::ReadWrite,
                    AccessControl::SupervisorOnly,
                )
                .expect("vm: could not map worker stack pages");
            worker_stack.pages = WORKER_STACK_PAGES;
            worker_stack.start_vpn = vpn;
        }

        KernelAddressSpace {
            address_space,
            worker_stack,
        }
    }

    #[inline]
    fn root_ppn(&self) -> PPN {
        self.address_space.root_ppn()
    }

    fn worker_thread_stack_start_addr(&self) -> VirtualAddress {
        self.worker_stack.end_virt_addr()
    }
}
unsafe impl Sync for KernelAddressSpace {}

#[derive(Copy, Clone, Debug)]
enum CopyError {
    OutOfRangePage,
}

struct ProcessAddressSpace {
    address_space: AddressSpace,
}
impl ProcessAddressSpace {
    /// Creates a page table for user process and maps kernel into upper half of process address space
    fn init() -> Option<Self> {
        let address_space = AddressSpace::new().ok()?;
        let mut process_address_space = ProcessAddressSpace { address_space };
        process_address_space.map_kernel_in_process_address_space();
        Some(process_address_space)
    }

    /// Adds mapping of kernel virtual addresses inside process address space, accessible only by supervisor mode
    fn map_kernel_in_process_address_space(&mut self) {
        let kernel_page_table = get_kernel_address_space();
        for i in kernel_level2_indices() {
            *self.address_space.root.nth(i).bits_mut() =
                *kernel_page_table.address_space.root.nth(i).bits();
        }
    }

    fn create_page(
        &mut self,
        vpn: VPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<phys::PhysicalPage, AllocationError> {
        let page = phys::zalloc()?;
        self.address_space
            .map_page(vpn, page.ppn(), permissions, access_control)?;
        Ok(page)
    }

    fn copy_pages_from_buf(&mut self, starting_at: VPN, buf: PhysicalBuf) -> Result<(), CopyError> {
        for (page_idx, buf_slice) in buf.paged_iter().enumerate() {
            let page_vpn = starting_at.offset_by(page_idx);
            let dst_phys_addr = self
                .virt_to_phys_addr(page_vpn.to_address())
                .ok_or(CopyError::OutOfRangePage)?;
            unsafe {
                ptr::copy_nonoverlapping(
                    buf_slice.as_ptr(),
                    dst_phys_addr.as_byte_ptr_mut(),
                    buf_slice.len(),
                );
            }
        }
        Ok(())
    }

    #[inline]
    fn virt_to_phys_addr(&self, virt_addr: VirtualAddress) -> Option<PhysicalAddress> {
        self.address_space.virt_to_phys_addr(virt_addr)
    }

    #[inline]
    fn root_ppn(&self) -> PPN {
        self.address_space.root_ppn()
    }
}
impl Drop for ProcessAddressSpace {
    /// Deletes process data pages and page table pages
    fn drop(&mut self) {
        // Since the kernel is mapped into all process by adding entries that point to the same kernel page sub-tables, we do not want to delete these
        // So we only recursively delete VPN 2 entries (VPN 2) that do not overlap with kernel address space
        for index in non_kernel_level2_indices() {
            self.address_space.unmap_vpn2(index);
        }
        // Free the root page table frame itself
        phys::free(self.address_space.root_physical_page());
    }
}

/// Represents a segment of process address space
// TODO: use Range type instead of start vpn+length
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

pub struct PhysicalBuf<'a> {
    start_addr: PhysicalAddress,
    len: usize,
    _slice: PhantomData<&'a [u8]>,
}
impl<'a> PhysicalBuf<'a> {
    pub fn from_start_addr_and_len(start_addr: PhysicalAddress, len: usize) -> PhysicalBuf<'a> {
        PhysicalBuf {
            start_addr,
            len,
            _slice: PhantomData,
        }
    }

    fn as_memory_slice(&self) -> &[u8] {
        unsafe { slice::from_raw_parts(self.start_addr.as_byte_ptr_mut(), self.len) }
    }

    fn size_in_pages(&self) -> usize {
        let at_least = self.len / PAGE_SIZE;
        let rem = self.len % PAGE_SIZE;
        if rem == 0 {
            at_least
        } else {
            at_least + 1
        }
    }

    fn paged_iter(&'a self) -> impl Iterator<Item = &'a [u8]> + 'a {
        PagedBufferIterator {
            current_page: 0,
            buf: self,
        }
    }
}

struct PagedBufferIterator<'a> {
    current_page: usize,
    buf: &'a PhysicalBuf<'a>,
}
impl<'a> Iterator for PagedBufferIterator<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let current_page_idx = self.current_page;

        if current_page_idx >= self.buf.size_in_pages() {
            return None;
        }

        self.current_page += 1;

        let remaining_len = self.buf.len - (PAGE_SIZE * current_page_idx);
        // i.e. if the last page of the buffer, use actual remaining size
        let content_len = if remaining_len >= PAGE_SIZE {
            PAGE_SIZE
        } else {
            remaining_len
        };

        let slice = unsafe {
            slice::from_raw_parts(
                self.buf
                    .start_addr
                    .as_byte_ptr_mut()
                    .add(current_page_idx * PAGE_SIZE),
                content_len,
            )
        };
        Some(slice)
    }
}

pub struct Program<'a> {
    code_buf: PhysicalBuf<'a>,
}
impl<'a> Program<'a> {
    pub fn new(code_buf: PhysicalBuf<'a>) -> Program<'a> {
        Program { code_buf }
    }
}

const CODE_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x2000_0000);
const STACK_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x3000_0000);
const STACK_GUARD_PAGES: usize = 1;
const STACK_SIZE_IN_PAGES: usize = 2;
const KERNEL_STACK_SIZE_IN_PAGES: usize = 1;
pub struct ProcessVirtualMemory {
    address_space: ProcessAddressSpace,
    code_segment: MemorySegment,
    stack_segment: MemorySegment,
    kernel_stack_segment: MemorySegment,
    trapframe_ptr_segment: MemorySegment,
    trapframe_ptr: PhantomData<*mut Trapframe>,
}
impl ProcessVirtualMemory {
    /// Initializes the address space for a process by:
    /// - allocating and mapping a program stack page
    /// - allocating and mapping a program code page
    /// - loading program code
    /// - allocating and mapping a trapframe page
    /// - allocating and mapping a kernel stack page
    /// - mapping kernel space into upper half of process address space
    /// - initializing `sp` and `pc` of the trapframe
    pub fn new_with_program(program: Program) -> Option<ProcessVirtualMemory> {
        // TODO: free any allocated pages on initialization error

        let mut address_space = ProcessAddressSpace::init()?;

        // code pages
        let code_pages = program.code_buf.size_in_pages();
        for code_pg_idx in 0..code_pages {
            address_space
                .create_page(
                    CODE_START_VIRT_ADDR.vpn().offset_by(code_pg_idx),
                    Permissions::ReadExecute,
                    AccessControl::UserAccessible,
                )
                .ok()?;
        }
        address_space
            .copy_pages_from_buf(CODE_START_VIRT_ADDR.vpn(), program.code_buf)
            .ok()?;
        let code_segment = MemorySegment {
            start_vpn: CODE_START_VIRT_ADDR.vpn(),
            pages: code_pages,
        };

        // stack pages
        for stack_guard_pg_idx in 0..STACK_GUARD_PAGES {
            // TODO: add guard pages to MemorySegment?
            address_space
                .create_page(
                    STACK_START_VIRT_ADDR
                        .vpn()
                        .neg_offset_by(1 + stack_guard_pg_idx),
                    Permissions::ExecuteOnly,
                    AccessControl::SupervisorOnly,
                )
                .ok()?;
        }
        for stack_pg_idx in 0..STACK_SIZE_IN_PAGES {
            address_space
                .create_page(
                    STACK_START_VIRT_ADDR.vpn().offset_by(stack_pg_idx),
                    Permissions::ReadWrite,
                    AccessControl::UserAccessible,
                )
                .ok()?;
        }
        let stack_segment = MemorySegment {
            start_vpn: STACK_START_VIRT_ADDR.vpn(),
            pages: STACK_SIZE_IN_PAGES,
        };

        // trapframe pointer page
        address_space
            .create_page(
                TRAPFRAME_PTR_VIRT_ADDR.vpn(),
                Permissions::ReadWrite,
                AccessControl::SupervisorOnly,
            )
            .ok()?;
        let trapframe_ptr_segment = MemorySegment {
            start_vpn: TRAPFRAME_PTR_VIRT_ADDR.vpn(),
            pages: 1,
        };

        // kernel thread stack
        for kernel_stack_guard_pg_idx in 0..STACK_GUARD_PAGES {
            // TODO: add guard pages to MemorySegment?
            address_space
                .create_page(
                    KERNEL_STACK_VIRT_ADDR
                        .vpn()
                        .neg_offset_by(1 + kernel_stack_guard_pg_idx),
                    Permissions::ExecuteOnly,
                    AccessControl::SupervisorOnly,
                )
                .ok()?;
        }
        for kernel_stack_pg_idx in 0..KERNEL_STACK_SIZE_IN_PAGES {
            address_space
                .create_page(
                    KERNEL_STACK_VIRT_ADDR.vpn().offset_by(kernel_stack_pg_idx),
                    Permissions::ReadWrite,
                    AccessControl::SupervisorOnly,
                )
                .ok()?;
        }
        let kernel_stack_segment = MemorySegment {
            start_vpn: KERNEL_STACK_VIRT_ADDR.vpn(),
            pages: KERNEL_STACK_SIZE_IN_PAGES,
        };

        let memory = ProcessVirtualMemory {
            address_space,
            code_segment,
            stack_segment,
            kernel_stack_segment,
            trapframe_ptr_segment,
            trapframe_ptr: PhantomData,
        };
        Some(memory)
    }

    // TODO: model ownership of trapframe ptr in some better way
    #[inline]
    pub fn set_trapframe_ptr(&mut self, trapframe_ptr: *mut Trapframe) {
        let ptr_virt_addr = self.trapframe_ptr_segment.start_virt_addr();
        let ptr_phys_addr = self.address_space.virt_to_phys_addr(ptr_virt_addr).unwrap();
        let ptr = ptr_phys_addr.as_byte_ptr_mut().cast::<*mut Trapframe>();
        unsafe {
            *ptr = trapframe_ptr;
        }
    }

    #[inline]
    pub fn page_table_ppn(&self) -> PPN {
        self.address_space.root_ppn()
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
}

fn pages_between(from: PhysicalAddress, to: PhysicalAddress) -> usize {
    if !from.is_aligned(PAGE_SIZE) || !to.is_aligned(PAGE_SIZE) {
        panic!("vm: cannot compute page size difference between unaligned addresses");
    }
    (to - from) / PAGE_SIZE
}

fn divide_and_round_up(what: usize, by_what: usize) -> usize {
    let whole = what / by_what;
    let rem = what % by_what;
    whole + if rem == 0 { 0 } else { 1 }
}

// TODO: better utils for iterating over indices of different levels given a range of VPNs

/// Generates a range that covers all virtual page numbers that level 2 (top level) entry at `n`th index can address
fn vpn_range_for_nth_level2_element(idx: usize) -> core::ops::Range<VPN> {
    core::ops::Range {
        start: vpn_from_level2_idx(idx),
        end: vpn_from_level2_idx(idx + 1),
    }
}
fn vpn_from_level2_idx(idx: usize) -> VPN {
    let shift = 9 + 9;
    VPN::from_value(idx >> shift)
}
/// Components is a tuple (start, end) where start and end are tuples of (level2_idx, level1_idx, level0_idx)
fn vpn_range_to_components(range: core::ops::Range<VPN>) -> ((u64, u64, u64), (u64, u64, u64)) {
    let start = range.start;
    let end = range.end;

    let start_tup = (start.index2(), start.index1(), start.index0());
    let end_tup = (end.index2(), end.index1(), end.index0());

    (start_tup, end_tup)
}

/// Address space holds the root-level (level 2) page table and exposes methods for interacting with the address space
#[repr(transparent)]
struct AddressSpace {
    root: PageTable,
}
impl AddressSpace {
    /// Allocates a new physical page and initializes the root page table at it
    fn new() -> Result<Self, phys::AllocationError> {
        let phys_page = phys::zalloc()?;
        Ok(AddressSpace {
            root: PageTable::from_physical_page(&phys_page),
        })
    }

    #[inline]
    fn root_ppn(&self) -> PPN {
        self.root.ppn()
    }

    #[inline]
    fn root_physical_page(&self) -> phys::PhysicalPage {
        phys::PhysicalPage::from_memory_start_ptr(self.root.ppn().to_page_start_ptr())
    }

    fn virt_page_number_to_phys_page_number(&self, vpn: VPN) -> Option<PPN> {
        // NOTE: this does not support leaf nodes at any level, only at level 0

        let level1_table = self
            .root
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

    /// Creates a single map mapping from `virt_addr` to `phys_addr` using `root` page table (allocated with `phys::alloc`).
    /// Both `virt_addr` and `phys_addr` need to be PAGE_SIZE-aligned
    pub fn map_page(
        &mut self,
        vpn: VPN,
        ppn: PPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) -> Result<(), AllocationError> {
        fn get_or_create_subtable_for_vpn_segment(
            table: &mut PageTable,
            vpn_segment: usize,
        ) -> Result<PageTable, phys::AllocationError> {
            let mut entry_pointing_to_next_level_table = table.vpn_segment_entry(vpn_segment);

            if entry_pointing_to_next_level_table.valid() {
                Ok(entry_pointing_to_next_level_table
                    .pointed_to_page_table()
                    .expect("vm: cannot initialize subtable inside a valid leaf entry"))
            } else {
                let next_level_table_page = phys::zalloc()?;
                entry_pointing_to_next_level_table
                    .set_next_level_page_table_pointer(next_level_table_page.ppn());
                Ok(entry_pointing_to_next_level_table
                    .pointed_to_page_table()
                    .unwrap())
            }
        }

        fn create_leaf_entry_for_vpn_segment(
            table: &mut PageTable,
            vpn_segment: usize,
            ppn: PPN,
            permissions: Permissions,
            access_control: AccessControl,
        ) -> PageTableEntry {
            let mut entry_pointing_to_next_level_table = table.vpn_segment_entry(vpn_segment);
            if entry_pointing_to_next_level_table.valid() {
                panic!("leaf entry is already pointing to a data page");
            }
            entry_pointing_to_next_level_table.set_data_page_pointer(
                ppn,
                permissions,
                access_control,
            );
            entry_pointing_to_next_level_table
        }

        let mut level1_table =
            get_or_create_subtable_for_vpn_segment(&mut self.root, vpn.index2() as usize)?;
        let mut level0_table =
            get_or_create_subtable_for_vpn_segment(&mut level1_table, vpn.index1() as usize)?;
        create_leaf_entry_for_vpn_segment(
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
            self.map_page(
                base_vpn.offset_by(offset),
                base_ppn.offset_by(offset),
                permissions,
                access_control,
            )?;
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
    //                 invalidate_entry_and_free_pointed_to_physical_page(&mut level0_entry);
    //             }

    //             invalidate_entry_and_free_pointed_to_physical_page(&mut level1_entry);
    //         }

    //         invalidate_entry_and_free_pointed_to_physical_page(&mut level2_entry);
    //     }
    // }

    fn unmap_vpn2(&mut self, vpn2: usize) {
        fn invalidate_entry_and_free_pointed_to_physical_page(entry: &mut PageTableEntry) {
            // TODO: freeing pages containing page tables vs pages containing data should probably go through different flows, or otherwise reflect ownership better
            phys::free(
                entry
                    .pointed_to_physical_page()
                    .expect("cannot free pointed physical page of an invalid page table entry"),
            );
            entry.set_valid(false);
        }

        let mut level2_entry = self.root.nth(vpn2);
        if level2_entry.valid() {
            let level1_table = &mut level2_entry
                .pointed_to_page_table()
                .expect("could not find level 1 page table");

            for mut level1_entry in level1_table.valid_entries_iter_mut() {
                let level0_table = &mut level1_entry
                    .pointed_to_page_table()
                    .expect("could not find level 0 page table");

                for mut level0_entry in level0_table.valid_entries_iter_mut() {
                    invalidate_entry_and_free_pointed_to_physical_page(&mut level0_entry);
                }

                invalidate_entry_and_free_pointed_to_physical_page(&mut level1_entry);
            }

            invalidate_entry_and_free_pointed_to_physical_page(&mut level2_entry)
        }
    }
}

pub fn print_kernel_debug_info() {
    let root = &get_kernel_address_space().address_space.root;

    // FIXME: this can cause stack overflow
    println!("\npage table at: {:#x}", root.ppn().to_address());
    println!("- LEVEL 2");
    for (sub2_idx, sub2_entry) in root.iter().enumerate() {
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

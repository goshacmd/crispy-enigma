//! Virtual memory system.
//! Uses 3-level page tables (RISC-V Sv39 mode), each 4Kb long. Does not support megapages and gigapages.

// TODO: wrapper types that indicate level of page table/page entry
// TODO: rust-ify PageTable and PageTableEntry structs so that a relationship between them exists, so that we can free them/etc as we would other, normal data structures

use bit_field::BitField;
use core::marker::PhantomData;
use core::mem::MaybeUninit;

use crate::memory::{phys, PhysicalAddress, VirtualAddress, PAGE_SIZE, PPN, VPN};
use crate::platform::QemuVirtMachine::{self, map_mmio_addr, map_physical_addr};
use crate::riscv::{s_csr, sfence_vma_all};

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

    let page = phys::zalloc().expect("vm: failed to allocate a page for kernel");
    unsafe {
        KERNEL_ROOT_PAGE_TABLE.write(RootPageTable::from_physical_page(page));
    }

    let kern_table = get_kernel_page_table();
    // TODO: move set up of these mappings to `platform`, maybe?
    // Map memory-mapped IO devices to the very high virtual addresses
    // - UART registers (read & write)
    kern_table
        .map_many_pages(
            map_mmio_addr(QemuVirtMachine::UART0).vpn(),
            QemuVirtMachine::UART0.ppn(),
            1,
            Permissions::ReadWrite,
            false,
        )
        .expect("vm: could not map UART region for the kernel");

    // - PLIC registers (read & write)
    kern_table
        .map_many_pages(
            map_mmio_addr(QemuVirtMachine::PLIC).vpn(),
            QemuVirtMachine::PLIC.ppn(),
            1024,
            Permissions::ReadWrite,
            false,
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
            false,
        )
        .expect("vm: could not map kernel executable region for the kernel");

    // - the rest of the physical memory that we'll be using (read & write)
    kern_table
        .map_many_pages(
            map_physical_addr(QemuVirtMachine::TEXT_END()).vpn(),
            QemuVirtMachine::TEXT_END().ppn(),
            pages_between(QemuVirtMachine::TEXT_END(), QemuVirtMachine::HEAP_END()),
            Permissions::ReadWrite,
            false,
        )
        .expect("vm: could not map rest of physical memory region for the kernel");

    // TODO: other mappings? (other devices, kernel stack for each process, etc)
}

/// Configures current hart to enable kernel page table mapping
pub fn init_hart() {
    switch_to_kernel_page_table();
}

#[inline]
pub fn switch_to_kernel_page_table() {
    sfence_vma_all();
    let satp = s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        0,
        get_kernel_page_table().ppn().value(),
    );
    s_csr::set_satp(satp);
    sfence_vma_all();
}

/// Adds mapping of kernel virtual addresses inside process address space, accessible only by supervisor mode
pub fn map_kernel_in_process_address_space(process_page_table: &mut RootPageTable) {
    let kernel_page_table = get_kernel_page_table();
    // start with 1; 0 is the only root-level entry that will be used by user process anyway
    for i in 1..511 {
        *process_page_table.page_table.nth(i).bits() = *kernel_page_table.page_table.nth(i).bits();
    }
}

pub fn has_mapped_kernel() -> bool {
    // FIXME: might be a bit fragile?
    // whether satp has been activated or not is ultimately hart state, so it can't just be `static`
    // if this starts to affect performance, the alternative is to always add the offset, and only start using any IO devices (like the console)
    // only after paging has been enabled (probably less optimal, though)
    s_csr::satp().mode() != s_csr::SatpMode::Bare
}

static mut KERNEL_ROOT_PAGE_TABLE: MaybeUninit<RootPageTable> = MaybeUninit::uninit();
#[inline]
pub fn get_kernel_page_table() -> &'static mut RootPageTable {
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
pub struct RootPageTable {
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
        user_mode_accessible: bool,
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
            user_mode_accessible,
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
        user_mode_accessible: bool,
    ) -> Result<(), AllocationError> {
        for offset in 0..num_pages {
            let result = self.map_page(
                base_vpn.offset_by(offset),
                base_ppn.offset_by(offset),
                permissions,
                user_mode_accessible,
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
        user_mode_accessible: bool,
    ) -> PageTableEntry {
        let mut entry = table.vpn_segment_entry(vpn_segment);

        entry.set_data_page_pointer(ppn, permissions, user_mode_accessible);

        entry
    }
}

/// Index is a segment of VPN. In a three-level page table system, the virtual address will have three such VPN segments in it.
/// vpn[2] indexes root page table
/// vpn[1] indexes the next level page table
/// vpn[0] indexes the next level page tablr
const ENTRIES_PER_TABLE: usize = 512;
type RawPageTable = [RawPageTableEntry; ENTRIES_PER_TABLE];

#[repr(transparent)]
pub struct PageTable {
    mem_ptr: *mut RawPageTable,
}
impl PageTable {
    fn from_ppn(ppn: PPN) -> PageTable {
        PageTable {
            mem_ptr: ppn.to_page_start_ptr().cast::<RawPageTable>(),
        }
    }

    fn from_physical_page(page: &phys::PhysicalPage) -> PageTable {
        PageTable {
            mem_ptr: page.as_byte_ptr_mut().cast::<RawPageTable>(),
        }
    }

    /// Returns physical memory page
    fn ppn(&self) -> PPN {
        let addr = PhysicalAddress::new(self.mem_ptr as usize);
        addr.ppn()
    }

    /// Returns a lower-level page table for the VPN segment, but only if the entry is marked as valid and is non-leaf
    fn get_subtable_for_vpn_segment(&self, vpn_segment: usize) -> Option<PageTable> {
        let entry = self.vpn_segment_entry(vpn_segment);
        entry.pointed_to_page_table()
    }

    /// Get an entry by its index (VPN segment)
    fn vpn_segment_entry(&self, vpn_segment: usize) -> PageTableEntry {
        self.nth(vpn_segment)
    }

    /// Get an iterator over valid entries of the page table
    // FIXME: drop the `static` lifetime specifier
    fn valid_entries_iter_mut<'a>(&'a mut self) -> impl Iterator<Item = PageTableEntry> + 'a {
        self.iter().filter(|entry| entry.valid())
    }

    fn iter<'a>(&'a self) -> impl Iterator<Item = PageTableEntry> + 'a {
        PageTableIter {
            curr: 0,
            page_table: self,
        }
    }

    fn nth(&self, index: usize) -> PageTableEntry {
        let entry_ptr = unsafe { self.mem_ptr.cast::<RawPageTableEntry>().add(index) };
        PageTableEntry::from_ptr(entry_ptr)
    }
}

struct PageTableIter<'a> {
    curr: usize,
    page_table: &'a PageTable,
}

impl<'a> Iterator for PageTableIter<'a> {
    type Item = PageTableEntry;

    fn next(&mut self) -> Option<Self::Item> {
        let current = self.curr;
        if current >= ENTRIES_PER_TABLE {
            return None;
        }
        self.curr += 1;

        Some(self.page_table.nth(current))
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Permissions {
    NextLevelPointer,
    ReadOnly,
    ReadWrite,
    ExecuteOnly,
    ReadExecute,
    ReadWriteExecute,
}
impl Permissions {
    #[inline]
    fn from_bits(bits: u64) -> Permissions {
        match bits {
            0b000 => Self::NextLevelPointer,
            0b001 => Self::ReadOnly,
            0b011 => Self::ReadWrite,
            0b100 => Self::ExecuteOnly,
            0b101 => Self::ReadExecute,
            0b111 => Self::ReadWriteExecute,
            _ => unreachable!(),
        }
    }

    #[inline]
    fn to_bits(&self) -> u64 {
        match self {
            Self::NextLevelPointer => 0b000,
            Self::ReadOnly => 0b001,
            Self::ReadWrite => 0b011,
            Self::ExecuteOnly => 0b100,
            Self::ReadExecute => 0b101,
            Self::ReadWriteExecute => 0b111,
        }
    }
}

/// See https://five-embeddev.com/riscv-isa-manual/latest/supervisor.html#sec:sv39
type RawPageTableEntry = u64;

#[repr(transparent)]
struct PageTableEntry {
    mem_ptr: *mut RawPageTableEntry,
}
impl PageTableEntry {
    fn from_ptr(mem_ptr: *mut RawPageTableEntry) -> PageTableEntry {
        PageTableEntry { mem_ptr }
    }

    #[inline]
    fn bits(&self) -> &mut u64 {
        unsafe { self.mem_ptr.as_mut().unwrap() }
    }

    fn set_next_level_page_table_pointer(&mut self, ppn: PPN) {
        *self.bits() = 0;
        self.set_ppn(ppn);
        self.set_valid(true);
    }

    fn set_data_page_pointer(&mut self, ppn: PPN, p: Permissions, user_mode_accessible: bool) {
        *self.bits() = 0;
        self.set_ppn(ppn);
        self.set_permissions(p);
        self.set_user_mode_accessible(user_mode_accessible);
        self.set_valid(true);
    }

    #[inline]
    fn valid(&self) -> bool {
        self.bits().get_bit(0)
    }

    #[inline]
    fn set_valid(&mut self, v: bool) {
        self.bits().set_bit(0, v);
    }

    #[inline]
    fn permissions(&self) -> Permissions {
        Permissions::from_bits(self.bits().get_bits(1..4))
    }

    #[inline]
    fn set_permissions(&mut self, p: Permissions) {
        self.bits().set_bits(1..4, p.to_bits());
    }

    #[inline]
    fn is_leaf(&self) -> bool {
        self.permissions() != Permissions::NextLevelPointer
    }

    #[inline]
    fn user_mode_accessible(&self) -> bool {
        self.bits().get_bit(4)
    }

    #[inline]
    fn set_user_mode_accessible(&mut self, v: bool) {
        self.bits().set_bit(4, v);
    }

    #[inline]
    fn global(&self) -> bool {
        self.bits().get_bit(5)
    }

    #[inline]
    fn set_global(&mut self, v: bool) {
        self.bits().set_bit(5, v);
    }

    #[inline]
    fn accessed(&self) -> bool {
        self.bits().get_bit(6)
    }

    #[inline]
    fn set_accessed(&mut self, v: bool) {
        self.bits().set_bit(6, v);
    }

    #[inline]
    fn dirty(&self) -> bool {
        self.bits().get_bit(7)
    }

    #[inline]
    fn set_dirty(&mut self, v: bool) {
        self.bits().set_bit(7, v);
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    fn supervisor_bits(&self) -> u64 {
        self.bits().get_bits(8..11)
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    fn set_supervisor_bits(&mut self, v: u64) {
        self.bits().set_bits(8..11, v);
    }

    #[inline]
    /// Physical page number
    fn ppn(&self) -> PPN {
        PPN::from_value(self.bits().get_bits(10..54))
    }

    #[inline]
    fn set_ppn(&mut self, ppn: PPN) {
        self.bits().set_bits(10..54, ppn.value());
    }

    /// Get the physical page that this table entry points to.
    /// In case of leaf entries, that would be the data page;
    /// in case of non-leaf entries, that would be a page containing another level of page table
    fn pointed_to_physical_page(&mut self) -> Option<phys::PhysicalPage> {
        if !self.valid() {
            return None;
        }
        Some(phys::PhysicalPage::from_memory_start_ptr(
            self.ppn().to_page_start_ptr(),
        ))
    }

    /// Get the page table that this table entry points to. Will return None if called on a non-leaf entry
    fn pointed_to_page_table(&self) -> Option<PageTable> {
        if !self.valid() || self.is_leaf() {
            return None;
        }
        Some(PageTable::from_ppn(self.ppn()))
    }
}

pub fn print_debug_info(root: &RootPageTable) {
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
        continue;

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

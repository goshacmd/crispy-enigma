//! Virtual memory system.
//! Uses 3-level page tables (RISC-V Sv39 mode), each 4Kb long. Does not support megapages and gigapages.

use bit_field::BitField;
use core::mem::MaybeUninit;

use crate::kmem;
use crate::platform::QemuVirtMachine::{self, PAGE_SIZE};
use crate::riscv::{s_csr, sfence_vma_all};
use crate::util::Address;

#[derive(Copy, Clone, Debug)]
pub enum AllocationError {
    PageError(kmem::AllocationError),
    MapNonAligned,
}
impl From<kmem::AllocationError> for AllocationError {
    fn from(kmem_error: kmem::AllocationError) -> Self {
        AllocationError::PageError(kmem_error)
    }
}

/// Sets up kernel's page table and mappings, should only be done once
#[must_use]
pub fn init() {
    assert!(
        core::mem::size_of::<PageTable>() == PAGE_SIZE,
        "vm: page table size is not what was expected"
    );
    assert!(
        core::mem::size_of::<PageTableEntry>() == 8,
        "vm: page table entry size is not what was expected"
    );
    let page = kmem::alloc().expect("vm: failed to allocate a page for kernel");
    unsafe {
        KERNEL_ROOT_PAGE_TABLE.write(RootPageTable::from_physical_page(page));
    }

    let kern_table = get_kernel_page_table();
    // Make a (mostly) direct-map page table for the kernel
    // - UART registers (read & write)
    kern_table
        .map_many_pages(
            VirtualAddress(QemuVirtMachine::UART0),
            PhysicalAddress(QemuVirtMachine::UART0),
            1,
            Permissions::ReadWrite,
            false,
        )
        .expect("vm: could not map UART region for the kernel");
    // - kernel text & executable (read & exec)
    kern_table
        .map_many_pages(
            VirtualAddress(QemuVirtMachine::KERNEL_START),
            PhysicalAddress(QemuVirtMachine::KERNEL_START),
            pages_between(QemuVirtMachine::KERNEL_START, QemuVirtMachine::TEXT_END()),
            Permissions::ReadExecute,
            false,
        )
        .expect("vm: could not map kernel executable region for the kernel");
    // - the rest of the physical memory that we'll be using (read & write)
    kern_table
        .map_many_pages(
            VirtualAddress(QemuVirtMachine::TEXT_END()),
            PhysicalAddress(QemuVirtMachine::TEXT_END()),
            pages_between(QemuVirtMachine::TEXT_END(), QemuVirtMachine::HEAP_END()),
            Permissions::ReadWrite,
            false,
        )
        .expect("vm: could not map rest of physical memory region for the kernel");

    // TODO: other mappings? (other devices, kernel stack for each process, etc)
}

/// Configures current hart to enable kernel page table mapping
#[must_use]
pub fn init_hart() {
    sfence_vma_all();
    let satp = s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        0,
        get_kernel_page_table().ppn().value(),
    );
    s_csr::set_satp(satp);
    sfence_vma_all();
}

static mut KERNEL_ROOT_PAGE_TABLE: MaybeUninit<RootPageTable> = MaybeUninit::uninit();
#[inline]
pub fn get_kernel_page_table() -> &'static mut RootPageTable {
    unsafe { KERNEL_ROOT_PAGE_TABLE.assume_init_mut() }
}

fn pages_between(from: Address, to: Address) -> usize {
    if !from.is_aligned(PAGE_SIZE) || !to.is_aligned(PAGE_SIZE) {
        panic!("vm: cannot compute page size difference between unaligned addresses");
    }
    (to - from) / PAGE_SIZE
}

/// Level-2 (root) page table
///
/// Its methods only make sense at the root table level.
/// Only this struct is exposed outside of `vm` module
pub struct RootPageTable(&'static mut PageTable);
impl RootPageTable {
    /// Initializes a page table from a given page by zeroing its contents
    fn from_physical_page(phys_page: &'static mut kmem::PhysicalPage) -> RootPageTable {
        phys_page.zero();
        RootPageTable(PageTable::from_physical_page(phys_page))
    }

    #[inline]
    fn ppn(&self) -> PPN {
        self.0.ppn()
    }

    /// Creates a single map mapping from `virt_addr` to `phys_addr` using `root` page table (allocated with `kmem::alloc`).
    /// Both `virt_addr` and `phys_addr` need to be PAGE_SIZE-aligned
    pub fn map_page(
        &mut self,
        virt_addr: VirtualAddress,
        phys_addr: PhysicalAddress,
        permissions: Permissions,
        user_mode_accessible: bool,
    ) -> Result<(), AllocationError> {
        if !virt_addr.is_aligned() || !phys_addr.is_aligned() {
            return Err(AllocationError::MapNonAligned);
        }

        let level1_table = self
            .0
            .init_subtable_for_vpn_segment(virt_addr.vpn2() as usize)?;
        let level0_table = level1_table.init_subtable_for_vpn_segment(virt_addr.vpn1() as usize)?;
        level0_table.init_leaf_for_vpn_segment(
            virt_addr.vpn0() as usize,
            phys_addr.ppn(),
            permissions,
            user_mode_accessible,
        );

        return Ok(());
    }

    /// Creates `N` page mappings from `virt_addr .. virt_addr + N*PAGE_SIZE` to `phys_addr .. phys_addr + N*PAGE_SIZE`
    pub fn map_many_pages(
        &mut self,
        base_virt_addr: VirtualAddress,
        base_phys_addr: PhysicalAddress,
        num_pages: usize,
        permissions: Permissions,
        user_mode_accessible: bool,
    ) -> Result<(), AllocationError> {
        for offset in 0..num_pages {
            let result = self.map_page(
                base_virt_addr.offset_by(offset),
                base_phys_addr.offset_by(offset),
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
    pub fn unmap_all(&mut self) {
        for level2_entry in self.0.valid_entries_iter_mut() {
            let level1_table = &mut level2_entry.pointed_to_page_table_mut();

            for level1_entry in level1_table.valid_entries_iter_mut() {
                let level0_table = &mut level1_entry.pointed_to_page_table_mut();

                for level0_entry in level0_table.valid_entries_iter_mut() {
                    level0_entry.invalidate_and_free_pointed_to_physical_page();
                }

                level1_entry.invalidate_and_free_pointed_to_physical_page();
            }

            level2_entry.invalidate_and_free_pointed_to_physical_page();
            // the above call already does the invalidation
            // level2_entry.set_valid(false);
        }
    }

    /// Resolves virtual address to physical address
    pub fn virt_to_phys_addr(&self, virt_addr: VirtualAddress) -> Option<PhysicalAddress> {
        // NOTE: this does not support leaf nodes at any level, only at level 0

        let level1_table = self
            .0
            .get_subtable_for_vpn_segment(virt_addr.vpn2() as usize)?;
        let level0_table = level1_table.get_subtable_for_vpn_segment(virt_addr.vpn1() as usize)?;
        let level0_entry = level0_table.vpn_segment_entry(virt_addr.vpn0() as usize);
        if !level0_entry.valid() || !level0_entry.is_leaf() {
            return None;
        }

        Some(PhysicalAddress::from_ppn_and_offset(
            level0_entry.ppn(),
            virt_addr.offset(),
        ))
    }
}

#[repr(C)]
pub struct PageTable {
    /// Index is a segment of VPN. In a three-level page table system, the virtual address will have three such VPN segments in it.
    /// vpn[2] indexes root page table
    /// vpn[1] indexes the next level page table
    /// vpn[0] indexes the next level page tablr
    entries: [PageTableEntry; 512],
}
impl PageTable {
    fn from_physical_page_ptr(phys_page_ptr: *mut kmem::PhysicalPage) -> &'static mut PageTable {
        let table_ptr = phys_page_ptr.cast::<PageTable>();
        unsafe { table_ptr.as_mut().unwrap() }
    }

    fn from_physical_page(phys_page: &mut kmem::PhysicalPage) -> &mut PageTable {
        let page_ptr = phys_page.as_byte_ptr_mut().cast::<kmem::PhysicalPage>();
        PageTable::from_physical_page_ptr(page_ptr)
    }

    /// Returns physical memory address
    fn addr(&self) -> Address {
        Address((self as *const Self) as usize)
    }

    /// Returns physical memory page
    fn ppn(&self) -> PPN {
        PPN::from_address(self.addr())
    }

    /// Init `n`th entry as a secondary-level page table (if not initialized already).
    /// Will mark the entry as valid and make it point to a new page containing the new table
    fn init_subtable_for_vpn_segment(
        &mut self,
        vpn_segment: usize,
    ) -> Result<&mut PageTable, kmem::AllocationError> {
        let entry = self.vpn_segment_entry_mut(vpn_segment);

        if entry.valid() {
            if entry.is_leaf() {
                panic!("vm: cannot initialize subtable inside a valid leaf entry")
            }
            return Ok(entry.pointed_to_page_table_mut());
        }

        // Allocate a new page
        let page_res = kmem::alloc();
        if let Err(err) = page_res {
            return Err(err);
        }
        let page = page_res.unwrap();
        // and clean it
        page.zero();

        entry.set_next_level_page_table_pointer(PPN::from_address(page.addr()));

        Ok(entry.pointed_to_page_table_mut())
    }

    /// Init `n`th entry as an entry pointing to a data page (leaf entry).
    /// Does not allocate the data page, instead it expects to receive the allocated page reference (PPN) as an argument
    fn init_leaf_for_vpn_segment(
        &mut self,
        vpn_segment: usize,
        ppn: PPN,
        permissions: Permissions,
        user_mode_accessible: bool,
    ) -> &mut PageTableEntry {
        let entry = self.vpn_segment_entry_mut(vpn_segment);

        entry.set_data_page_pointer(ppn, permissions, user_mode_accessible);

        entry
    }

    /// Returns a lower-level page table for the VPN segment, but only if the entry is marked as valid and is non-leaf
    fn get_subtable_for_vpn_segment(&self, vpn_segment: usize) -> Option<&PageTable> {
        let entry = self.vpn_segment_entry(vpn_segment);
        if !entry.valid() || entry.is_leaf() {
            return None;
        }
        Some(entry.pointed_to_page_table())
    }

    /// Get an entry by its index (VPN segment) - mutable
    fn vpn_segment_entry_mut(&mut self, vpn_segment: usize) -> &mut PageTableEntry {
        &mut self.entries[vpn_segment]
    }

    /// Get an entry by its index (VPN segment)
    fn vpn_segment_entry(&self, vpn_segment: usize) -> &PageTableEntry {
        &self.entries[vpn_segment]
    }

    /// Get an iterator over valid entries of the page table
    fn valid_entries_iter_mut(&mut self) -> impl Iterator<Item = &mut PageTableEntry> {
        self.entries.iter_mut().filter(|entry| entry.valid())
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
struct PageTableEntry(u64);
impl PageTableEntry {
    fn set_next_level_page_table_pointer(&mut self, ppn: PPN) {
        self.0 = 0;
        self.set_ppn(ppn);
        self.set_valid(true);
    }

    fn set_data_page_pointer(&mut self, ppn: PPN, p: Permissions, user_mode_accessible: bool) {
        self.0 = 0;
        self.set_ppn(ppn);
        self.set_permissions(p);
        self.set_user_mode_accessible(user_mode_accessible);
        self.set_valid(true);
    }

    #[inline]
    fn valid(&self) -> bool {
        self.0.get_bit(0)
    }

    #[inline]
    fn set_valid(&mut self, v: bool) {
        self.0.set_bit(0, v);
    }

    #[inline]
    fn permissions(&self) -> Permissions {
        Permissions::from_bits(self.0.get_bits(1..4))
    }

    #[inline]
    fn set_permissions(&mut self, p: Permissions) {
        self.0.set_bits(1..4, p.to_bits());
    }

    #[inline]
    fn is_leaf(&self) -> bool {
        self.permissions() != Permissions::NextLevelPointer
    }

    #[inline]
    fn user_mode_accessible(&self) -> bool {
        self.0.get_bit(4)
    }

    #[inline]
    fn set_user_mode_accessible(&mut self, v: bool) {
        self.0.set_bit(4, v);
    }

    #[inline]
    fn global(&self) -> bool {
        self.0.get_bit(5)
    }

    #[inline]
    fn set_global(&mut self, v: bool) {
        self.0.set_bit(5, v);
    }

    #[inline]
    fn accessed(&self) -> bool {
        self.0.get_bit(6)
    }

    #[inline]
    fn set_accessed(&mut self, v: bool) {
        self.0.set_bit(6, v);
    }

    #[inline]
    fn dirty(&self) -> bool {
        self.0.get_bit(7)
    }

    #[inline]
    fn set_dirty(&mut self, v: bool) {
        self.0.set_bit(7, v);
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    fn supervisor_bits(&self) -> u64 {
        self.0.get_bits(8..11)
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    fn set_supervisor_bits(&mut self, v: u64) {
        self.0.set_bits(8..11, v);
    }

    #[inline]
    /// Physical page number
    fn ppn(&self) -> PPN {
        PPN(self.0.get_bits(10..54) as usize)
    }

    #[inline]
    fn set_ppn(&mut self, ppn: PPN) {
        self.0.set_bits(10..54, ppn.value());
    }

    /// Free the physical page that this entry points to
    fn invalidate_and_free_pointed_to_physical_page(&mut self) {
        kmem::free(self.pointed_to_physical_page());
        self.set_valid(false);
    }

    /// Get a pointer to the physical page that this entry points to
    fn pointed_to_physical_page_ptr(&mut self) -> *mut kmem::PhysicalPage {
        self.ppn().to_page_ptr()
    }

    /// Get the physical page that this table entry points to.
    /// In case of leaf entries, that would be the data page;
    /// in case of non-leaf entries, that would be a page containing another level of page table
    fn pointed_to_physical_page(&mut self) -> &mut kmem::PhysicalPage {
        unsafe { self.pointed_to_physical_page_ptr().as_mut().unwrap() }
    }

    /// Get a pointer to the page table that this entry points to. Will panic if called on a non-leaf entry
    fn pointed_to_page_table_ptr(&self) -> *mut PageTable {
        if self.is_leaf() {
            panic!("leaf table entires do not point to tables");
        }
        self.ppn().to_page_table_ptr()
    }

    /// Get the page table that this table entry points to. Will panic if called on a non-leaf entry
    fn pointed_to_page_table(&self) -> &PageTable {
        unsafe { self.pointed_to_page_table_ptr().as_ref().unwrap() }
    }

    /// Get a mutable ref to the page table that this table entry points to. Will panic if called on a non-leaf entry
    fn pointed_to_page_table_mut(&mut self) -> &mut PageTable {
        unsafe { self.pointed_to_page_table_ptr().as_mut().unwrap() }
    }
}

/// PPN is `address << 12` (aka / 4096). A separate struct is used to give meaning and distinguish from Address, etc
struct PPN(usize);
impl PPN {
    fn from_address(addr: Address) -> PPN {
        PPN(addr._as_usize() >> 12)
    }

    fn to_address(&self) -> Address {
        Address((self.0 << 12) as usize)
    }

    fn to_offset_address(&self, offset: u64) -> Address {
        self.to_address().offset(offset as usize)
    }

    fn to_page_ptr(&self) -> *mut kmem::PhysicalPage {
        self.to_address()
            .as_byte_ptr_mut()
            .cast::<kmem::PhysicalPage>()
    }

    fn to_page_table_ptr(&self) -> *mut PageTable {
        self.to_address().as_byte_ptr_mut().cast::<PageTable>()
    }

    fn value(&self) -> u64 {
        self.0 as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
// actually only 56-bit long
pub struct PhysicalAddress(Address);
impl PhysicalAddress {
    pub fn new(addr: Address) -> PhysicalAddress {
        PhysicalAddress(addr)
    }

    fn from_ppn_and_offset(ppn: PPN, offset: u64) -> PhysicalAddress {
        PhysicalAddress(ppn.to_offset_address(offset))
    }

    #[inline]
    pub fn addr(&self) -> Address {
        self.0
    }

    #[inline]
    fn is_aligned(&self) -> bool {
        self.0.is_aligned(PAGE_SIZE)
    }

    /// Constructs a new address by adding N pages (`N*PAGE_SIZE`) to current address
    #[inline]
    fn offset_by(&self, page_offset: usize) -> PhysicalAddress {
        PhysicalAddress(self.0.offset(page_offset * PAGE_SIZE))
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.0._as_u64()
    }

    #[inline]
    fn offset(&self) -> u64 {
        self.bits().get_bits(0..12)
    }

    #[inline]
    fn ppn(&self) -> PPN {
        PPN(self.bits().get_bits(12..56) as usize)
    }

    // #[inline]
    // fn ppn0(&self) -> u64 {
    //     self.bits().get_bits(12..21)
    // }

    // #[inline]
    // fn ppn1(&self) -> u64 {
    //     self.bits().get_bits(21..30)
    // }

    // #[inline]
    // fn ppn2(&self) -> u64 {
    //     self.bits().get_bits(30..56)
    // }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
// actually 39-bit long
pub struct VirtualAddress(Address);
impl VirtualAddress {
    pub fn new(addr: Address) -> VirtualAddress {
        VirtualAddress(addr)
    }

    #[inline]
    pub fn addr(&self) -> Address {
        self.0
    }

    #[inline]
    fn is_aligned(&self) -> bool {
        self.0.is_aligned(PAGE_SIZE)
    }

    /// Constructs a new address by adding N pages (`N*PAGE_SIZE`) to current address
    #[inline]
    fn offset_by(&self, page_offset: usize) -> VirtualAddress {
        VirtualAddress(self.0.offset(page_offset * PAGE_SIZE))
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.0._as_u64()
    }

    #[inline]
    fn offset(&self) -> u64 {
        self.bits().get_bits(0..12)
    }

    #[inline]
    fn vpn0(&self) -> u64 {
        self.bits().get_bits(12..21)
    }

    #[inline]
    fn vpn1(&self) -> u64 {
        self.bits().get_bits(21..30)
    }

    #[inline]
    fn vpn2(&self) -> u64 {
        self.bits().get_bits(30..39)
    }
}

pub fn print_debug_info(root: &RootPageTable) {
    // TODO: why does this break sometimes?
    println!("\npage table at: {:#x}", root.ppn().to_address());
    println!("- LEVEL 2");
    for (sub2_idx, sub2_entry) in root.0.entries.iter().enumerate() {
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
            .entries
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
                .entries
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

//! RISC-V 3-level page table structures

use bit_field::BitField;

use crate::memory::{phys, PhysicalAddress, PPN};

/// Index is a segment of VPN. In a three-level page table system, the virtual address will have three such VPN segments in it.
/// vpn[2] indexes root page table
/// vpn[1] indexes the next level page table
/// vpn[0] indexes the next level page table
const ENTRIES_PER_TABLE: usize = 512;
pub type RawPageTable = [RawPageTableEntry; ENTRIES_PER_TABLE];

#[repr(transparent)]
pub struct PageTable {
    mem_ptr: *mut RawPageTable,
}
impl PageTable {
    pub fn from_ppn(ppn: PPN) -> PageTable {
        PageTable {
            mem_ptr: ppn.to_page_start_ptr().cast::<RawPageTable>(),
        }
    }

    pub fn from_physical_page(page: &phys::PhysicalPage) -> PageTable {
        PageTable {
            mem_ptr: page.as_byte_ptr_mut().cast::<RawPageTable>(),
        }
    }

    /// Returns physical memory page
    pub fn ppn(&self) -> PPN {
        let addr = PhysicalAddress::new(self.mem_ptr as usize);
        addr.ppn()
    }

    /// Returns a lower-level page table for the VPN segment, but only if the entry is marked as valid and is non-leaf
    pub fn get_subtable_for_vpn_segment(&self, vpn_segment: usize) -> Option<PageTable> {
        let entry = self.vpn_segment_entry(vpn_segment);
        entry.pointed_to_page_table()
    }

    /// Get an entry by its index (VPN segment)
    pub fn vpn_segment_entry(&self, vpn_segment: usize) -> PageTableEntry {
        self.nth(vpn_segment)
    }

    /// Get an iterator over valid entries of the page table
    // FIXME: drop the `static` lifetime specifier
    pub fn valid_entries_iter_mut<'a>(&'a mut self) -> impl Iterator<Item = PageTableEntry> + 'a {
        self.iter().filter(|entry| entry.valid())
    }

    pub fn iter<'a>(&'a self) -> impl Iterator<Item = PageTableEntry> + 'a {
        PageTableIter {
            curr: 0,
            page_table: self,
        }
    }

    pub fn nth(&self, index: usize) -> PageTableEntry {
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

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum AccessControl {
    UserAccessible,
    SupervisorOnly,
}

/// See https://five-embeddev.com/riscv-isa-manual/latest/supervisor.html#sec:sv39
pub type RawPageTableEntry = u64;

#[repr(transparent)]
pub struct PageTableEntry {
    mem_ptr: *mut RawPageTableEntry,
}
impl PageTableEntry {
    fn from_ptr(mem_ptr: *mut RawPageTableEntry) -> PageTableEntry {
        PageTableEntry { mem_ptr }
    }

    #[inline]
    pub fn bits(&self) -> &u64 {
        unsafe { self.mem_ptr.as_ref().unwrap() }
    }

    #[inline]
    pub fn bits_mut(&mut self) -> &mut u64 {
        unsafe { self.mem_ptr.as_mut().unwrap() }
    }

    pub fn set_next_level_page_table_pointer(&mut self, ppn: PPN) {
        *self.bits_mut() = 0;
        self.set_ppn(ppn);
        self.set_valid(true);
    }

    pub fn set_data_page_pointer(
        &mut self,
        ppn: PPN,
        permissions: Permissions,
        access_control: AccessControl,
    ) {
        *self.bits_mut() = 0;
        self.set_ppn(ppn);
        self.set_permissions(permissions);
        self.set_access_control(access_control);
        self.set_valid(true);
    }

    #[inline]
    pub fn valid(&self) -> bool {
        self.bits().get_bit(0)
    }

    #[inline]
    pub fn set_valid(&mut self, v: bool) {
        self.bits_mut().set_bit(0, v);
    }

    #[inline]
    pub fn permissions(&self) -> Permissions {
        Permissions::from_bits(self.bits().get_bits(1..4))
    }

    #[inline]
    pub fn set_permissions(&mut self, p: Permissions) {
        self.bits_mut().set_bits(1..4, p.to_bits());
    }

    #[inline]
    pub fn is_leaf(&self) -> bool {
        self.permissions() != Permissions::NextLevelPointer
    }

    #[inline]
    pub fn access_control(&self) -> AccessControl {
        if self.bits().get_bit(4) {
            AccessControl::UserAccessible
        } else {
            AccessControl::SupervisorOnly
        }
    }

    #[inline]
    // bit 4 is true when the entry is user-accessible
    pub fn set_access_control(&mut self, v: AccessControl) {
        match v {
            AccessControl::SupervisorOnly => self.bits_mut().set_bit(4, false),
            AccessControl::UserAccessible => self.bits_mut().set_bit(4, true),
        };
    }

    #[inline]
    pub fn global(&self) -> bool {
        self.bits().get_bit(5)
    }

    #[inline]
    pub fn set_global(&mut self, v: bool) {
        self.bits_mut().set_bit(5, v);
    }

    #[inline]
    pub fn accessed(&self) -> bool {
        self.bits().get_bit(6)
    }

    #[inline]
    pub fn set_accessed(&mut self, v: bool) {
        self.bits_mut().set_bit(6, v);
    }

    #[inline]
    pub fn dirty(&self) -> bool {
        self.bits().get_bit(7)
    }

    #[inline]
    pub fn set_dirty(&mut self, v: bool) {
        self.bits_mut().set_bit(7, v);
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    pub fn supervisor_bits(&self) -> u64 {
        self.bits().get_bits(8..11)
    }

    #[inline]
    /// These bits are not interpreted by the CPU, supervisor is free to use them however
    pub fn set_supervisor_bits(&mut self, v: u64) {
        self.bits_mut().set_bits(8..11, v);
    }

    #[inline]
    /// Physical page number
    pub fn ppn(&self) -> PPN {
        PPN::from_value(self.bits().get_bits(10..54))
    }

    #[inline]
    pub fn set_ppn(&mut self, ppn: PPN) {
        self.bits_mut().set_bits(10..54, ppn.value());
    }

    /// Get the physical page that this table entry points to.
    /// In case of leaf entries, that would be the data page;
    /// in case of non-leaf entries, that would be a page containing another level of page table
    pub fn pointed_to_physical_page(&mut self) -> Option<phys::PhysicalPage> {
        if !self.valid() {
            return None;
        }
        Some(phys::PhysicalPage::from_memory_start_ptr(
            self.ppn().to_page_start_ptr(),
        ))
    }

    /// Get the page table that this table entry points to. Will return None if called on a non-leaf entry
    pub fn pointed_to_page_table(&self) -> Option<PageTable> {
        if !self.valid() || self.is_leaf() {
            return None;
        }
        Some(PageTable::from_ppn(self.ppn()))
    }
}

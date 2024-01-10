/// QEMU virtual machine is the only one supported
pub mod QemuVirtMachine {
    use crate::kernel::get_fdt;
    use crate::memory::{vm, PhysicalAddress, VirtualAddress};

    // TODO: query actual number of harts, somehow?
    pub const HARTS: usize = 4;

    pub const PLIC_UART0_ID: u32 = 10;
    pub const PLIC_VIRTIO0_ID: u32 = 1;

    // physical memory layout
    pub const BOOT_ROM: PhysicalAddress = PhysicalAddress::new(0x0000_1000);
    pub const CLINT: PhysicalAddress = PhysicalAddress::new(0x0200_0000);
    pub const PLIC: PhysicalAddress = PhysicalAddress::new(0x0c00_0000);
    pub const UART0: PhysicalAddress = PhysicalAddress::new(0x1000_0000);
    pub const VIRTIO0: PhysicalAddress = PhysicalAddress::new(0x1000_1000); // TODO: probe?
    pub const KERNEL_START: PhysicalAddress = PhysicalAddress::new(0x8000_0000); // TODO: use _memory_start from linker script
                                                                                 // followed by unused RAM

    // memory-mapped IO addresses are ofset to be at the very high virtual addresses
    const MAX_VIRT_ADDR: usize = 0x40_0000_0000; // 2^38; actually 2^39 (0x80_0000_0000) but that wasn't quite working
    const MMIO_VIRT_OFFSET: usize = MAX_VIRT_ADDR - KERNEL_START.as_usize();
    // the rest of physical memory (kernel code, data, stack, as well as the heap portion) are mapped 1:1

    // trapframe pointer page is placed at a fixed address for user<->kernel thread context switch
    // only available inside user process address space
    pub const TRAPFRAME_PTR_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x30_0000_0000);

    // each process maps its own kernel thread stack at this virtual address
    // only available inside user process address space
    // TODO: make stack go downward from here (would also allow to grow it as needed?)
    pub const KERNEL_STACK_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x20_0000_0000);

    // per-hart worker threads inside kernel have their stacks starting at this address
    // TODO: make stack go downward from here (would also allow to grow it as needed?)
    pub const WORKER_THREAD_STACK_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x10_0000_0000);

    #[inline]
    /// Transform a physical memory-mapped IO device address into the virtual one.
    /// This is necessary because the kernel remaps MMIO to higher addresses.
    /// This takes into account whether mapping is currently enabled.
    /// Just adding the offset is more efficient than walking kernel page table
    pub fn resolve_mmio_addr(phys_addr: PhysicalAddress) -> VirtualAddress {
        let offset = if vm::has_mapped_kernel() {
            MMIO_VIRT_OFFSET
        } else {
            0
        };
        VirtualAddress::new(phys_addr.as_usize() + offset)
    }

    #[inline]
    /// Used to create VM memory mapping: Transform a physical memory-mapped IO device address into the virtual one.
    /// This is necessary because the kernel remaps MMIO to higher addresses.
    pub fn map_mmio_addr(phys_addr: PhysicalAddress) -> VirtualAddress {
        VirtualAddress::new(phys_addr.as_usize() + MMIO_VIRT_OFFSET)
    }

    #[inline]
    /// Used to create VM memory mapping.
    /// Non-MMIO addresses are currently identity-mapped, but it does not hurt to have this for more flexibility in the future
    pub fn map_physical_addr(phys_addr: PhysicalAddress) -> VirtualAddress {
        VirtualAddress::new(phys_addr.as_usize())
    }

    pub fn ram_size() -> usize {
        get_fdt().memory().regions().nth(0).unwrap().size.unwrap()
    }

    pub fn TEXT_END() -> PhysicalAddress {
        PhysicalAddress::new(unsafe { _TEXT_END as usize })
    }

    pub fn STACK_START() -> PhysicalAddress {
        PhysicalAddress::new(unsafe { _STACK_START as usize })
    }

    pub struct InterruptStack {
        pub top: usize,
        pub size: usize,
    }

    pub fn interrupt_stack_for_hart(hartid: u8) -> InterruptStack {
        let segment_start = unsafe { _INTERRUPT_STACK_START as usize };
        let size = unsafe { _HART_INTERRUPT_STACK_SIZE as usize };

        InterruptStack {
            top: segment_start + ((1 + hartid as usize) * size),
            size,
        }
    }

    pub fn heap_start() -> PhysicalAddress {
        PhysicalAddress::new(unsafe { _HEAP_START as usize })
    }

    pub fn heap_end() -> PhysicalAddress {
        memory_end()
    }

    fn memory_start() -> PhysicalAddress {
        PhysicalAddress::new(unsafe { _MEMORY_START as usize })
    }

    fn memory_end() -> PhysicalAddress {
        // FIXME: why is subtracting 2mb seems to be needed?
        memory_start().offset_by(ram_size() - 2 * 1024 * 1024)
    }

    extern "C" {
        static _MEMORY_START: *mut u8;
        static _TEXT_END: *mut u8;
        static _STACK_START: *mut u8;
        static _STACK_END: *mut u8;
        static _INTERRUPT_STACK_START: *mut u8;
        static _INTERRUPT_STACK_END: *mut u8;
        static _HART_INTERRUPT_STACK_SIZE: *mut u8;
        static _HEAP_START: *mut u8;
    }
}

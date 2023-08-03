#![allow(non_snake_case)]

/// QEMU virtual machine is the only one supported
pub mod QemuVirtMachine {
    use crate::util::Address;

    pub const HARTS: usize = 4;

    // memory layout
    pub const BOOT_ROM: Address = Address(0x0000_1000);
    pub const CLINT: Address = Address(0x0200_0000);
    pub const PLIC: Address = Address(0x0C00_0000);
    pub const UART0: Address = Address(0x1000_0000);
    pub const RAM_SIZE: Address = Address(256 * 1024 * 1024); // 256mb
    pub const KERNEL_START: Address = Address(0x8000_0000); // TODO: use _memory_start from linker script
                                                            // followed by unused RAM

    pub const PAGE_SIZE: usize = 0x1000; // 4kb

    pub fn TEXT_END() -> Address {
        Address(unsafe { _TEXT_END as usize })
    }

    pub fn STACK_START() -> Address {
        Address(unsafe { _STACK_START as usize })
    }

    pub fn HEAP_START() -> Address {
        Address(unsafe { _HEAP_START as usize })
    }

    pub fn HEAP_END() -> Address {
        Address(unsafe { _HEAP_END as usize })
    }

    extern "C" {
        static _TEXT_END: *mut u8;
        static _STACK_START: *mut u8;
        static _STACK_END: *mut u8;
        static _HEAP_START: *mut u8;
        static _HEAP_END: *mut u8;
    }
}

// FIXME: get rid of this once user programs can be loaded from ELF on disk

use crate::memory::{vm::PhysicalBuf, PhysicalAddress};

macro_rules! syscall_print {
        ($x:expr) => {
            asm!("li a7, 1", "ecall", in("a0") $x);
        };
    }

macro_rules! syscall_exit {
        ($x:expr) => {
            asm!("li a7, 9", "ecall", in("a0") $x);
        };
    }

const TEST_PROGRAM_SIZE: usize = 2048;

mod test_program1 {
    use core::arch::asm;

    pub extern "C" fn test_program1() {
        unsafe {
            asm!("li a1, 5");
            let mut x = 5;
            loop {
                asm!("addi a1, a1, 1");
                x += 1;

                if x % 500000000 == 0 {
                    (800 as *mut u8).write(1); // this _should_ raise an exception and kill the process
                    break;
                }

                if x % 100000000 == 0 {
                    syscall_print!(x);
                }
            }
            syscall_exit!(0);
        }
    }
}

pub fn load_test_program1() -> PhysicalBuf<'static> {
    let program_addr =
        PhysicalAddress::new((test_program1::test_program1 as *const ()).expose_provenance());
    let program_size = TEST_PROGRAM_SIZE;

    PhysicalBuf::from_start_addr_and_len(program_addr, program_size)
}

mod test_program2 {
    use core::arch::asm;

    pub extern "C" fn test_program2() {
        unsafe {
            asm!("li a1, 5");
            let mut x = 0;
            loop {
                asm!("addi a1, a1, 1");
                x += 1;

                if x % 50 == 0 {
                    break;
                }

                if x % 10 == 0 {
                    syscall_print!(x);
                }
            }
            syscall_exit!(0);
        }
    }
}

pub fn load_test_program2() -> PhysicalBuf<'static> {
    let program_addr =
        PhysicalAddress::new((test_program2::test_program2 as *const ()).expose_provenance());
    let program_size = TEST_PROGRAM_SIZE;

    PhysicalBuf::from_start_addr_and_len(program_addr, program_size)
}

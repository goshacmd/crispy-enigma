//! Supervisor mode trap handling

use core::arch::global_asm;

use crate::kernel::{get_hartid, get_uart};
use crate::platform::QemuVirtMachine;
use crate::plic;
use crate::riscv::{
    m_csr::{TrapMode, Tvec},
    s_csr::{self, STrap},
};
use crate::spinlock::Spinlock;

pub fn init() {}

pub fn init_hart() {
    let handler_addr = addr_of_asm_kernel_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);

    // FIXME: timer not quite working properly;
    // for some reason, timer interrupt is fired much, much more frequentyl
    interrupts_on(); // FIXME: rm from here? should probably be enabled smarter, like in xv6, in e.g. scheduler and stuff
}

#[derive(Clone, Copy)]
struct HartInterruptsStatus {
    num_pauses: isize,
    prev_interrupts_enabled: bool,
}
static mut HART_INT_STATUS: [HartInterruptsStatus; QemuVirtMachine::HARTS] =
    [HartInterruptsStatus {
        num_pauses: 0,
        prev_interrupts_enabled: false,
    }; QemuVirtMachine::HARTS];
fn hart_int_status() -> &'static mut HartInterruptsStatus {
    unsafe { &mut HART_INT_STATUS[get_hartid() as usize] }
}

pub fn interrupts_enabled() -> bool {
    s_csr::sstatus().sie()
}

/// Run the passed closure by pausing interrupts before execution and unpausing after.
/// Calls to `without_interrupts` are ok to nest. See comment for `pause_interrupts`
// TODO: non-callback based idea: https://github.com/RWTH-OS/eduOS-rs/blob/master/src/scheduler/mod.rs
pub fn without_interrupts<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    pause_interrupts();
    let ret = f();
    unpause_interrupts();
    return ret;
}

/// If possible, prefer `without_interrupts`.
/// Like `interrupts_off`, except it's supposed to be matched with `unpause_interrupts`.
/// Interrupts are actually unpaused when number of pauses and unpauses are equal.
/// If interrupts were initially off, then they will stay off
pub fn pause_interrupts() {
    let old = interrupts_enabled();

    interrupts_off();
    if hart_int_status().num_pauses == 0 {
        hart_int_status().prev_interrupts_enabled = old;
    }
    hart_int_status().num_pauses += 1;
}

pub fn unpause_interrupts() {
    if interrupts_enabled() {
        panic!("interrupts already enabled");
    }
    if hart_int_status().num_pauses < 1 {
        panic!("invalid interrupts state");
    }

    hart_int_status().num_pauses -= 1;

    if hart_int_status().num_pauses == 0 && hart_int_status().prev_interrupts_enabled {
        interrupts_on();
    }
}

/// Enables device interrupts
pub fn interrupts_on() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(true));
}
/// Disables device interrupts
pub fn interrupts_off() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(false));
}

// clock interrupt is raised in machine mode as supervisor software interrupt
fn handle_clock_interrupt() {
    if get_hartid() == 0 {
        clock_interrupt();
    }

    // acknowledge software interrupt by clearning SSIE bit in sip,
    s_csr::set_sip(s_csr::sip().set_supervisor_soft(false));
}

fn handle_device_interrupt() {
    if let Some(interrupt) = plic::next() {
        match interrupt {
            QemuVirtMachine::PLIC_UART_ID => get_uart().handle_interrupt(),
            _ => println!("unknown PLIC interrupt: id {}", interrupt),
        }

        plic::complete(interrupt);
    }
}

/// Gets called via assembly code if an interrupt occurs while running in S-mode
#[no_mangle]
extern "C" fn s_kernel_trap_handler() {
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();

    // TODO: print helpful info in case of kernel exceptions

    match scause.trap() {
        STrap::Interrupt(int) => match int {
            // software interrupt means it's machine-level-forwarded timer interrupt
            s_csr::Interrupt::SupervisorSoft => handle_clock_interrupt(),
            s_csr::Interrupt::SupervisorExternal => handle_device_interrupt(),
            _ => println!("other kernel interrupt: {:?}", int),
        },
        STrap::Exception(exc) => {
            // TODO: handle exceptions in kernel and user code differently
            panic!("kernel exception occurred: {:?}", exc)
        }
    }
}

/// Gets called via assembly code if an interrupt occurs while running in U-mode
#[no_mangle]
extern "C" fn s_user_trap_handler() {
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();

    // TODO: print helpful info in case of kernel exceptions

    match scause.trap() {
        STrap::Interrupt(int) => match int {
            // software interrupt means it's machine-level-forwarded timer interrupt
            s_csr::Interrupt::SupervisorSoft => handle_clock_interrupt(),
            s_csr::Interrupt::SupervisorExternal => handle_device_interrupt(),
            _ => println!("other user interrupt: {:?}", int),
        },
        STrap::Exception(exc) => {
            // TODO: handle exceptions in kernel and user code differently
            panic!("user exception occurred: {:?}", exc)
        }
    }
}

static mut TICKS: Spinlock<u64> = Spinlock::new(0);
fn clock_interrupt() {
    let mut ticks = unsafe { TICKS.lock() };
    *ticks = 1;
}

#[inline]
fn addr_of_asm_kernel_interrupt_handler() -> u64 {
    _supervisor_kernel_interrupt_handler as *const u64 as u64
}

#[inline]
fn addr_of_asm_user_interrupt_handler() -> u64 {
    _supervisor_user_interrupt_handler as *const u64 as u64
}

// TODO: save floating point registers, too?

macro_rules! save_registers_on_stack {
    () => {
        r#"
            # make room on stack for registers
            addi sp, sp, -256

            # save the registers
            sd ra, 0(sp)
            sd sp, 8(sp)
            sd gp, 16(gp)
            sd tp, 24(sp)
            sd t0, 32(sp)
            sd t1, 40(sp)
            sd t2, 48(sp)
            sd s0, 56(sp)
            sd s1, 64(sp)
            sd a0, 72(sp)
            sd a1, 80(sp)
            sd a2, 88(sp)
            sd a3, 96(sp)
            sd a4, 104(sp)
            sd a5, 112(sp)
            sd a6, 120(sp)
            sd a7, 128(sp)
            sd s2, 136(sp)
            sd s3, 144(sp)
            sd s4, 152(sp)
            sd s5, 160(sp)
            sd s6, 168(sp)
            sd s7, 176(sp)
            sd s8, 184(sp)
            sd s9, 192(sp)
            sd s10, 200(sp)
            sd s11, 208(sp)
            sd t3, 216(sp)
            sd t4, 224(sp)
            sd t5, 232(sp)
            sd t6, 240(sp)
        "#
    };
}

macro_rules! restore_registers_from_stack {
    () => {
        r#"
            # restore registers
            ld ra, 0(sp)
            ld sp, 8(sp)
            ld gp, 16(gp)
            # skip restoring tp since it contains hartid
            ld t0, 32(sp)
            ld t1, 40(sp)
            ld t2, 48(sp)
            ld s0, 56(sp)
            ld s1, 64(sp)
            ld a0, 72(sp)
            ld a1, 80(sp)
            ld a2, 88(sp)
            ld a3, 96(sp)
            ld a4, 104(sp)
            ld a5, 112(sp)
            ld a6, 120(sp)
            ld a7, 128(sp)
            ld s2, 136(sp)
            ld s3, 144(sp)
            ld s4, 152(sp)
            ld s5, 160(sp)
            ld s6, 168(sp)
            ld s7, 176(sp)
            ld s8, 184(sp)
            ld s9, 192(sp)
            ld s10, 200(sp)
            ld s11, 208(sp)
            ld t3, 216(sp)
            ld t4, 224(sp)
            ld t5, 232(sp)
            ld t6, 240(sp)
        
            addi sp, sp, 256
        "#
    };
}

// Timer interrupts will come here via machine-mode handler, everything else will come here directly.
// Push all registers onto hart's kernel stack, call Rust handler, then restore registers and sret.
// It's important that this is 4-aligned as RISC-V uses the least two bits to encode other trap handler information
global_asm!(
    "
.global _supervisor_kernel_interrupt_handler
.align 4
_supervisor_kernel_interrupt_handler:",
    save_registers_on_stack!(),
    "
    # call Rust handler
    call s_kernel_trap_handler
    ",
    restore_registers_from_stack!(),
    "
    # return
    sret
"
);
// TODO
global_asm!(
    "
.global _supervisor_user_interrupt_handler
.align 4
_supervisor_user_interrupt_handler:
    # TODO
    j _supervisor_user_interrupt_handler
"
);
extern "C" {
    fn _supervisor_kernel_interrupt_handler() -> ();
    fn _supervisor_user_interrupt_handler() -> ();
}

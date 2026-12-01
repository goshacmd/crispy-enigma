//! Supervisor mode trap handling

use core::arch::{asm, global_asm};
use core::num::NonZeroUsize;

use crate::arch::get_hartid;
use crate::device::plic;
use crate::exec::context_switch::{
    restore_kernel_gp, switch_to_trap_stack_and_push_registers_onto_stack, CPURegisters,
};
use crate::exec::{
    self, get_hart,
    syscall::{handle_syscall, SyscallOutcome},
};
use crate::kernel::{handle_uart0_interrupt, handle_virtio0_interrupt};
use crate::panic::has_panicked;
use crate::platform::QemuVirtMachine;
use crate::riscv::{
    m_csr::{TrapMode, Tvec},
    s_csr::{self, STrap},
};
use crate::time::record_tick_in_interrupt;

pub fn init() {}

pub fn init_hart() {
    activate_kernel_interrupt_handler();

    // FIXME: only used for the wip trap handling with separate interrupt stack
    let hartid = get_hartid();
    let hart_trap_stack: usize =
        crate::platform::QemuVirtMachine::interrupt_stack_for_hart(hartid).top;
    setup_interrupt_stack(hart_trap_stack, hartid as usize);

    bare_interrupts_on(); // FIXME: rm from here? should probably be enabled smarter, like in xv6, in e.g. scheduler and stuff
}

pub fn activate_kernel_interrupt_handler() {
    let handler_addr = addr_of_asm_kernel_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);
}

pub fn activate_kernel_thread_interrupt_handler() {
    // TODO:
    let handler_addr = addr_of_asm_kernel_thread_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);
}

pub fn activate_user_process_interrupt_handler() {
    let handler_addr = addr_of_asm_user_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);
}

#[inline]
fn setup_interrupt_stack(base_stack_addr: usize, hartid: usize) {
    // store hart id at stack top
    let top_ptr = (base_stack_addr - 8) as *mut usize;
    unsafe {
        *top_ptr = hartid as usize;
    }

    // set stack addr
    unsafe {
        asm!("csrw sscratch, {}", in(reg) base_stack_addr - 16);
    }
}

#[derive(Debug, Copy, Clone)]
pub enum InterruptsStatus {
    Unpaused,
    Paused {
        depth: NonZeroUsize,
        prev_enabled: bool,
    },
}
impl InterruptsStatus {
    pub const fn empty() -> Self {
        InterruptsStatus::Unpaused
    }

    fn pause(&self, old: bool) -> Self {
        match self {
            InterruptsStatus::Unpaused => InterruptsStatus::Paused {
                depth: NonZeroUsize::new(1).unwrap(),
                prev_enabled: old,
            },
            InterruptsStatus::Paused {
                depth,
                prev_enabled,
            } => InterruptsStatus::Paused {
                depth: NonZeroUsize::new(depth.get() + 1).unwrap(),
                prev_enabled: *prev_enabled,
            },
        }
    }

    fn unpause(&self) -> (Self, bool) {
        match self {
            InterruptsStatus::Unpaused => panic!("already unpaused"),
            InterruptsStatus::Paused {
                depth,
                prev_enabled,
            } => {
                if depth.get() == 1 {
                    (InterruptsStatus::Unpaused, *prev_enabled)
                } else {
                    (
                        InterruptsStatus::Paused {
                            depth: NonZeroUsize::new(depth.get() - 1).unwrap(),
                            prev_enabled: *prev_enabled,
                        },
                        false,
                    )
                }
            }
        }
    }
}

#[inline]
// FIXME: for some reason, reading sstatus (and possinly other csr's) via a function produces a different (wrong)
// output than using an asm! block with the same instructions directly
pub fn interrupts_enabled() -> bool {
    s_csr::sstatus().sie()
}

#[inline]
/// Enables device interrupts
pub fn bare_interrupts_on() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(true));
}
#[inline]
/// Disables device interrupts
pub fn bare_interrupts_off() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(false));
}

/// Run the passed closure by pausing interrupts before execution and unpausing after.
/// Calls to `without_interrupts` are ok to nest. See comment for `pause_interrupts`
pub fn without_interrupts<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    let pause_guard = pause_interrupts();
    let ret = f();
    drop(pause_guard);
    ret
}

/// Preempts interrupts until it's dropped.
/// Aware of whether it was created in an interrupt handler or not so that the matching unpause is not performed if the pause was not actually performed
/// (as is the case inside interrupt handlers - we don't want to accidentally enable interrupts while inside an interrupt handler)
pub struct InterruptPauseGuard {
    created_while_in_interrupt_handler: bool,
    _phantom: core::marker::PhantomData<*const ()>, // unimpl Send
}
// TODO: ideally should disallow automatic `Drop` so that unpause is always done manually
impl InterruptPauseGuard {
    fn new() -> Self {
        let created_while_in_interrupt_handler = get_hart().is_in_interrupt_handler();
        InterruptPauseGuard {
            created_while_in_interrupt_handler,
            _phantom: core::marker::PhantomData,
        }
    }
}
impl Drop for InterruptPauseGuard {
    fn drop(&mut self) {
        if self.created_while_in_interrupt_handler {
            return;
        } else {
            _unpause_interrupts();
        }
    }
}

/// If possible, prefer `without_interrupts`.
/// Like `interrupts_off`, except it's supposed to be matched with `unpause_interrupts`.
/// Interrupts are actually unpaused when number of pauses and unpauses are equal.
/// If interrupts were initially off, then they will stay off.
/// `InterruptPauseGuard` ensures that the matching unpause will be performed
#[must_use]
pub fn pause_interrupts() -> InterruptPauseGuard {
    let guard = InterruptPauseGuard::new();

    if guard.created_while_in_interrupt_handler {
        return guard;
    } else {
        _pause_interrupts();
        return guard;
    }
}

fn _pause_interrupts() {
    let old = interrupts_enabled();

    bare_interrupts_off();

    let interrupts_status_cell = get_hart().get_interrupts_status();
    let int_status = interrupts_status_cell.get();
    interrupts_status_cell.set(int_status.pause(old));
}

fn _unpause_interrupts() {
    if interrupts_enabled() {
        panic!("interrupts already enabled");
    }

    let interrupts_status_cell = get_hart().get_interrupts_status();
    let int_status = interrupts_status_cell.get();
    let (next, should_reenable) = int_status.unpause();
    interrupts_status_cell.set(next);

    if should_reenable {
        bare_interrupts_on();
    }
}

// clock interrupt is raised in machine mode as supervisor software interrupt
fn handle_clock_interrupt() {
    if get_hartid() == 0 {
        clock_interrupt();
    }

    // acknowledge software interrupt by clearing SSIE bit in sip,
    s_csr::set_sip(s_csr::sip().set_supervisor_soft(false));
}

fn clock_interrupt() {
    record_tick_in_interrupt();
}

fn handle_device_interrupt() {
    if let Some(interrupt) = plic::next() {
        match interrupt {
            QemuVirtMachine::PLIC_UART0_ID => handle_uart0_interrupt(),
            QemuVirtMachine::PLIC_VIRTIO0_ID => handle_virtio0_interrupt(),
            _ => println!("unknown PLIC interrupt: id {}", interrupt),
        }

        plic::complete(interrupt);
    }
}

// call from harts other than the one that panicked
fn stop_hart_on_panic() -> ! {
    loop {}
}

pub fn stop_hart_if_panicked() {
    if has_panicked() {
        stop_hart_on_panic()
    }
}

enum InterruptResult {
    Handled,
    Tick,
}

fn handle_interrupt(int: s_csr::Interrupt) -> InterruptResult {
    match int {
        // software interrupt means it's machine-level-forwarded timer interrupt
        s_csr::Interrupt::SupervisorSoft => {
            handle_clock_interrupt();
            return InterruptResult::Tick;
        }
        s_csr::Interrupt::SupervisorExternal => handle_device_interrupt(),
        // TODO: better handling?
        _ => println!("other interrupt: {:?}", int),
    };
    InterruptResult::Handled
}

// TODO: handle stack exceptions in s-mode (trap handler itself pushes to stack rn... so that won't work)
//       a better idea to handle that would for kernel processes (other than scheduler):
//       1) save registers to trap frame, not stack + 2) use separate stack (per hart?) for interrupt handler
//       and for that, trapframe page needs to be an array of pointers to trapframe, indexed by hartid; not the trapframe struct itself
//       since kernel threads (and in the future, user process threads) share the same address space

// TODO: implement kernel trap handler similar to others - i.e. using a separate interrupt stack (what about nesting?)

/// Gets called via assembly code if an interrupt occurs while running in S-mode
#[no_mangle]
unsafe extern "C" fn kernel_trap_handler(regs: *mut CPURegisters) -> ! {
    get_hart().in_kernel_trap_handler_and_switch(|| {
        let hartid = get_hartid();

        let sepc = s_csr::sepc();
        let _sstatus = s_csr::sstatus();
        let scause = s_csr::scause();

        // TODO: print helpful info in case of kernel exceptions

        match scause.trap() {
            STrap::Interrupt(int) => match handle_interrupt(int) {
                InterruptResult::Handled => {}
                InterruptResult::Tick => {}
            },
            STrap::Exception(exc) => {
                // TODO: handle exceptions in kernel and user code differently
                panic!(
                    "kernel exception occurred: {:?}, pc: {:x}, hart: {}",
                    exc, sepc, hartid
                );
            }
        }

        exec::KernelTrapOutcome::ResumeKernel(regs)
    });
}

#[no_mangle]
unsafe extern "C" fn exe_kernel_thread_trap_handler(regs: *mut CPURegisters) -> ! {
    get_hart().in_exe_kernel_trap_handler_and_switch(|kernel_thread_ptr| {
        let sepc = s_csr::sepc();
        let _sstatus = s_csr::sstatus();
        let scause = s_csr::scause();

        let tf = (*kernel_thread_ptr).trapframe_ptr();
        (*tf).pc = sepc as usize;
        (*tf).regs = *regs;

        match scause.trap() {
            STrap::Interrupt(int) => match handle_interrupt(int) {
                InterruptResult::Handled => {}
                InterruptResult::Tick => {
                    return exec::ExeKernelThreadTrapOutcome::YieldToScheduler;
                }
            },
            STrap::Exception(exc) => {
                // TODO: handle exceptions in kernel and user code differently
                panic!(
                    "kernel thread exception occurred: {:?}, pc: {:x}",
                    exc, sepc
                );
            }
        }

        exec::ExeKernelThreadTrapOutcome::SwitchKernelThreadFirstTime
    });
}

#[no_mangle]
unsafe extern "C" fn exe_user_trap_handler(regs: *mut CPURegisters) -> ! {
    get_hart().in_exe_user_trap_handler_and_switch(|proc| {
        let sepc = s_csr::sepc();
        let _sstatus = s_csr::sstatus();
        let scause = s_csr::scause();

        let tf = (*proc).trapframe_ptr();
        (*tf).pc = sepc as usize;
        (*tf).regs = *regs;

        match scause.trap() {
            STrap::Interrupt(int) => match handle_interrupt(int) {
                InterruptResult::Handled => {}
                InterruptResult::Tick => {
                    // TODO: decide if we want to give up CPU now
                    return exec::ExeUserTrapOutcome::YieldToScheduler;
                }
            },
            STrap::Exception(exc) => match exc {
                s_csr::Exception::UserEnvCall => {
                    // pc points at `ecall` instruction, but we want to return to the next instruction
                    (*tf).pc += 4;

                    // TODO: interrupts on?

                    match handle_syscall(proc) {
                        SyscallOutcome::Proceed => {}
                        SyscallOutcome::Exit(exit_code) => {
                            return exec::ExeUserTrapOutcome::ExitProcess(exit_code);
                        }
                    }
                }
                _ => {
                    return exec::ExeUserTrapOutcome::FaultProcess(exc);
                }
            },
        }
        exec::ExeUserTrapOutcome::SwitchToUser
    });
}

// TODO: use hart interrupt stacks in trap handlers

// Timer interrupts will come here via machine-mode handler, everything else will come here directly.
// Push all registers onto hart's kernel stack, call Rust handler, then restore registers and sret.
// It's important that this is 4-aligned as RISC-V uses the least two bits to encode other trap handler information
global_asm!(
    "
.global _supervisor_kernel_interrupt_handler
.align 4
_supervisor_kernel_interrupt_handler:",
    switch_to_trap_stack_and_push_registers_onto_stack!(),
    restore_kernel_gp!(),
    "
    call kernel_trap_handler
    # should never return, but in case it does, loop forever
_xk:
    j _xk
"
);

global_asm!(
    "
.global _supervisor_kernel_thread_interrupt_handler
.align 4
_supervisor_kernel_thread_interrupt_handler:",
    switch_to_trap_stack_and_push_registers_onto_stack!(),
    restore_kernel_gp!(),
    "
    call exe_kernel_thread_trap_handler
    # should never return, but in case it does, loop forever
_xkt:
    j _xkt
"
);

// This handler will get called if an interrupt happens while in user mode
global_asm!(
    "
.global _supervisor_user_interrupt_handler
.align 4
_supervisor_user_interrupt_handler:
",
    switch_to_trap_stack_and_push_registers_onto_stack!(),
    restore_kernel_gp!(),
    "call exe_user_trap_handler
    # should never return, but in case it does, loop forever
_xut:
    j _xut
"
);
extern "C" {
    fn _supervisor_kernel_interrupt_handler();
    fn _supervisor_user_interrupt_handler();
    fn _supervisor_kernel_thread_interrupt_handler();
}
#[inline]
fn addr_of_asm_kernel_interrupt_handler() -> u64 {
    _supervisor_kernel_interrupt_handler as *const u64 as u64
}
#[inline]
fn addr_of_asm_kernel_thread_interrupt_handler() -> u64 {
    _supervisor_kernel_thread_interrupt_handler as *const u64 as u64
}
#[inline]
fn addr_of_asm_user_interrupt_handler() -> u64 {
    _supervisor_user_interrupt_handler as *const u64 as u64
}

// TODO: proc macros for  to use like:
//
// #[stack_trap_handler]
// fn ... {}
// + generates addr_of_ and activate_ fns
//
// #[trapframe_trap_handler]
// fn ... {}

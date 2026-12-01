//! Supervisor mode trap handling

use core::arch::{asm, global_asm};

use crate::arch::get_hartid;
use crate::device::plic;
use crate::exec::context_switch::{
    restore_kernel_gp, switch_to_trap_stack_and_push_registers_onto_stack, CPURegisters,
};
use crate::exec::get_hart;
use crate::kernel::{handle_uart0_interrupt, handle_virtio0_interrupt};
use crate::panic::has_panicked;
use crate::platform::QemuVirtMachine;
use crate::riscv::{
    m_csr::{TrapMode, Tvec},
    s_csr,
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

pub enum InterruptResult {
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
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();
    let stval = s_csr::stval();

    get_hart().handle_kernel_trap(regs, sepc, sstatus, scause, stval, handle_interrupt);
}

#[no_mangle]
unsafe extern "C" fn exe_kernel_thread_trap_handler(regs: *mut CPURegisters) -> ! {
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();
    let stval = s_csr::stval();

    get_hart().handle_exe_kernel_thread_trap(regs, sepc, sstatus, scause, stval, handle_interrupt);
}

#[no_mangle]
unsafe extern "C" fn exe_user_trap_handler(regs: *mut CPURegisters) -> ! {
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();
    let stval = s_csr::stval();

    get_hart().handle_exe_user_trap(regs, sepc, sstatus, scause, stval, handle_interrupt);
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

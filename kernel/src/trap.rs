//! Supervisor mode trap handling

use core::arch::{asm, global_asm};

use crate::arch::get_hartid;
use crate::exec::context_switch::{
    CPURegisters, restore_kernel_gp, switch_to_trap_stack_and_push_registers_onto_stack,
};
use crate::exec::get_hart_unchecked;
use crate::panic::has_panicked;
use crate::riscv::{
    m_csr::{TrapMode, Tvec},
    s_csr,
};

pub fn init() {}

pub fn init_hart() {
    activate_kernel_interrupt_handler();

    // FIXME: only used for the wip trap handling with separate interrupt stack
    let hartid = get_hartid();
    let hart_trap_stack: usize =
        crate::platform::QemuVirtMachine::interrupt_stack_for_hart(hartid).top;
    setup_interrupt_stack(hart_trap_stack, hartid as usize);

    unsafe {
        bare_interrupts_on(); // FIXME: rm from here? should probably be enabled smarter, like in xv6, in e.g. scheduler and stuff
    }
}

pub fn activate_kernel_interrupt_handler() {
    let handler_addr = addr_of_asm_kernel_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    unsafe {
        s_csr::set_stvec(stvec);
    }
}

pub unsafe fn activate_kernel_thread_interrupt_handler() {
    // TODO:
    let handler_addr = addr_of_asm_kernel_thread_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    unsafe {
        s_csr::set_stvec(stvec);
    }
}

pub unsafe fn activate_user_process_interrupt_handler() {
    let handler_addr = addr_of_asm_user_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    unsafe {
        s_csr::set_stvec(stvec);
    }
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
pub unsafe fn bare_interrupts_on() -> bool {
    unsafe { s_csr::enable_sstatus_sie() }
}
#[inline]
/// Disables device interrupts
pub fn bare_interrupts_off() -> bool {
    s_csr::disable_sstatus_sie()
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

// TODO: handle stack exceptions in s-mode (trap handler itself pushes to stack rn... so that won't work)
//       a better idea to handle that would for kernel processes (other than scheduler):
//       1) save registers to trap frame, not stack + 2) use separate stack (per hart?) for interrupt handler
//       and for that, trapframe page needs to be an array of pointers to trapframe, indexed by hartid; not the trapframe struct itself
//       since kernel threads (and in the future, user process threads) share the same address space

// TODO: implement kernel trap handler similar to others - i.e. using a separate interrupt stack (what about nesting?)

pub struct RawTrapInfo {
    pub regs: *mut CPURegisters,
    pub sepc: u64,
    pub sstatus: s_csr::Sstatus,
    pub scause: s_csr::Scause,
    pub stval: u64,
}

fn make_raw_trap_info(regs: *mut CPURegisters) -> RawTrapInfo {
    let sepc = s_csr::sepc();
    let sstatus = s_csr::sstatus();
    let scause = s_csr::scause();
    let stval = s_csr::stval();

    RawTrapInfo {
        regs,
        sepc,
        sstatus,
        scause,
        stval,
    }
}

/// Gets called via assembly code if an interrupt occurs while running in S-mode
#[unsafe(no_mangle)]
unsafe extern "C" fn host_scheduler_trap_handler(regs: *mut CPURegisters) -> ! {
    let raw_trap_info = make_raw_trap_info(regs);
    unsafe {
        get_hart_unchecked().handle_kernel_trap(raw_trap_info);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn guest_kernel_thread_trap_handler(regs: *mut CPURegisters) -> ! {
    let raw_trap_info = make_raw_trap_info(regs);
    unsafe {
        get_hart_unchecked().handle_exe_kernel_thread_trap(raw_trap_info);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn guest_user_trap_handler(regs: *mut CPURegisters) -> ! {
    let raw_trap_info = make_raw_trap_info(regs);
    unsafe {
        get_hart_unchecked().handle_exe_user_trap(raw_trap_info);
    }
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
    call host_scheduler_trap_handler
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
    call guest_kernel_thread_trap_handler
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
    "call guest_user_trap_handler
    # should never return, but in case it does, loop forever
_xut:
    j _xut
"
);
unsafe extern "C" {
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

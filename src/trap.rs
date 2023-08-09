//! Supervisor mode trap handling

use core::arch::{asm, global_asm};

use crate::kernel::{get_hartid, get_uart};
use crate::memory::vm;
use crate::platform::QemuVirtMachine;
use crate::plic;
use crate::process;
use crate::riscv::{
    m_csr::{TrapMode, Tvec},
    s_csr::{self, STrap},
};
use crate::spinlock::Spinlock;
use crate::syscall::handle_syscall;

pub fn init() {}

pub fn init_hart() {
    activate_kernel_interrupt_handler();

    interrupts_on(); // FIXME: rm from here? should probably be enabled smarter, like in xv6, in e.g. scheduler and stuff
}

fn activate_kernel_interrupt_handler() {
    let handler_addr = addr_of_asm_kernel_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);
}

// TODO: this should be per-process instead of per hart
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

#[inline]
pub fn interrupts_enabled() -> bool {
    s_csr::sstatus().sie()
}

/// Enables device interrupts
pub fn interrupts_on() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(true));
}
/// Disables device interrupts
pub fn interrupts_off() {
    s_csr::set_sstatus(s_csr::sstatus().set_sie(false));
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

#[repr(C)]
#[derive(Clone, Copy, Debug)]
/// Describes the registers that are preserved when switching between kernel main thread and kernel thread in user process
pub struct HartContext {
    pub ra: usize, // 0
    pub sp: usize, // 8

    pub s0: usize,  // 16
    pub s1: usize,  // 24
    pub s2: usize,  // 32
    pub s3: usize,  // 40
    pub s4: usize,  // 48
    pub s5: usize,  // 56
    pub s6: usize,  // 64
    pub s7: usize,  // 72
    pub s8: usize,  // 80
    pub s9: usize,  // 88
    pub s10: usize, // 96
    pub s11: usize, // 108
}
impl HartContext {
    pub const fn empty() -> HartContext {
        HartContext {
            ra: 0,
            sp: 0,
            s0: 0,
            s1: 0,
            s2: 0,
            s3: 0,
            s4: 0,
            s5: 0,
            s6: 0,
            s7: 0,
            s8: 0,
            s9: 0,
            s10: 0,
            s11: 0,
        }
    }
}

// performs context switch between kernel threads (usually between main thread of a hart & a kernel thread of a user process)
// swaps `ra`, `sp`, and `s0`-`s11`
global_asm!(
    "
.global _switch_hart_thread_context
_switch_hart_thread_context:
    sd ra, 0(a0)
    sd sp, 8(a0)
    sd s0, 16(a0)
    sd s1, 24(a0)
    sd s2, 32(a0)
    sd s3, 40(a0)
    sd s4, 48(a0)
    sd s5, 56(a0)
    sd s6, 64(a0)
    sd s7, 72(a0)
    sd s8, 80(a0)
    sd s9, 88(a0)
    sd s10, 96(a0)
    sd s11, 104(a0)

    ld ra, 0(a1)
    ld sp, 8(a1)
    ld s0, 16(a1)
    ld s1, 24(a1)
    ld s2, 32(a1)
    ld s3, 40(a1)
    ld s4, 48(a1)
    ld s5, 56(a1)
    ld s6, 64(a1)
    ld s7, 72(a1)
    ld s8, 80(a1)
    ld s9, 88(a1)
    ld s10, 96(a1)
    ld s11, 104(a1)

    ret
"
);
extern "C" {
    fn _switch_hart_thread_context(old: *mut HartContext, new: *mut HartContext);
}

#[derive(Copy, Clone)]
struct HartExec {
    // TODO: replace pointer with ref
    current_process: Option<*mut process::Process>,
    main_thread_context: HartContext,
}
impl HartExec {
    const fn new() -> HartExec {
        HartExec {
            current_process: None,
            main_thread_context: HartContext::empty(),
        }
    }
}

/// When process kernel thread returns, execution will resume from this point
pub fn switch_to_main_kernel_thread(proc: &mut process::Process) {
    if interrupts_enabled() {
        println!("switch to main interruptable");
        loop {}
    }
    if hart_int_status().num_pauses > 0 {
        println!("cannot hold process kernel thread locks across switches to main thread");
        loop {}
    }

    let prev_interrupts_enabled = hart_int_status().prev_interrupts_enabled;

    let main_thread_context_ptr: *mut HartContext =
        &mut get_current_hart_exec().main_thread_context;
    let process_kernel_thread_context_ptr: *mut HartContext = &mut proc.kernel_thread_context;

    unsafe {
        _switch_hart_thread_context(process_kernel_thread_context_ptr, main_thread_context_ptr);
    }

    hart_int_status().prev_interrupts_enabled = prev_interrupts_enabled;
}

/// When main kernel thread returns, execution will resume from this point
pub fn switch_to_kernel_thread(proc: &mut process::Process) {
    s_csr::set_satp(s_csr::Satp::new(
        s_csr::SatpMode::Sv39,
        proc.pid,
        proc.page_table_ppn().value(),
    ));

    let main_thread_context_ptr: *mut HartContext =
        &mut get_current_hart_exec().main_thread_context;
    let process_kernel_thread_context_ptr: *mut HartContext = &mut proc.kernel_thread_context;

    unsafe {
        _switch_hart_thread_context(main_thread_context_ptr, process_kernel_thread_context_ptr);
    }
}

static mut HART_PROC: [HartExec; QemuVirtMachine::HARTS] =
    [HartExec::new(); QemuVirtMachine::HARTS];

fn get_current_hart_exec() -> &'static mut HartExec {
    unsafe { &mut HART_PROC[get_hartid() as usize] }
}

#[repr(C)]
#[derive(Debug)]
pub struct Trapframe {
    pub ra: usize,  // 0
    pub sp: usize,  // 8
    pub gp: usize,  // 16
    pub tp: usize,  // 24
    pub t0: usize,  // 32
    pub t1: usize,  // 40
    pub t2: usize,  // 48
    pub s0: usize,  // 56
    pub s1: usize,  // 64
    pub a0: usize,  // 72
    pub a1: usize,  // 80
    pub a2: usize,  // 88
    pub a3: usize,  // 96
    pub a4: usize,  // 104
    pub a5: usize,  // 112
    pub a6: usize,  // 120
    pub a7: usize,  // 128
    pub s2: usize,  // 136
    pub s3: usize,  // 144
    pub s4: usize,  // 152
    pub s5: usize,  // 160
    pub s6: usize,  // 168
    pub s7: usize,  // 176
    pub s8: usize,  // 184
    pub s9: usize,  // 192
    pub s10: usize, // 200
    pub s11: usize, // 208
    pub t3: usize,  // 216
    pub t4: usize,  // 224
    pub t5: usize,  // 232
    pub t6: usize,  // 240

    pub pc: usize,            // 248
    pub kernel_sp: usize,     // 256
    pub kernel_hartid: usize, // 264
}

/// Gets called via assembly code if an interrupt occurs while running in U-mode
/// This one should never return
/// This runs on the user process's kernel thread, as opposed to the main hart's thread
#[no_mangle]
extern "C" fn s_user_trap_handler() -> ! {
    // Now that we're in the kernel, switch to kernel interrupt handler
    activate_kernel_interrupt_handler();

    let hart_exec = get_current_hart_exec();
    let proc = unsafe { hart_exec.current_process.unwrap().as_mut() }.unwrap();
    // Save user program counter
    let tf = proc.trapframe_mut();
    tf.pc = s_csr::sepc() as usize;

    let scause = s_csr::scause();

    match scause.trap() {
        STrap::Interrupt(int) => match int {
            // software interrupt means it's machine-level-forwarded timer interrupt
            s_csr::Interrupt::SupervisorSoft => {
                handle_clock_interrupt();

                // TODO: decide if we want to give up CPU now
                process::yield_to_scheduler(proc);
            }
            s_csr::Interrupt::SupervisorExternal => handle_device_interrupt(),
            _ => println!("other user interrupt: {:?}", int),
        },
        STrap::Exception(exc) => match exc {
            s_csr::Exception::UserEnvCall => {
                // pc points at `ecall` instruction, but we want to return to the next instruction
                tf.pc += 4;

                // TODO: interrupts on?

                handle_syscall(proc);
            }
            _ => {
                // TODO: handle exceptions in kernel and user code differently
                panic!("user exception occurred: {:?}", exc)
            }
        },
    }

    // go back to user program
    switch_to_user_mode();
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

// when switching from user process to kernel (via interrupts), we should restore `gp` register
// it does not change across kernel threads so it doesn't make sense to save it in trapframe or hart context structures
macro_rules! restore_gp {
    () => {
        r#"
            la gp, __global_pointer$
        "#
    };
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

macro_rules! load_trapframe_addr_into_a0 {
    () => {
        // FIXME: use platform constant, somehow (procedural macro, maybe?)
        // this number is 0x30_0000_0000 in decimal
        r#"
            li a0, 206158430208
        "#
    };
}

/// expects pointer to process trapframe as a0
macro_rules! restore_user_registers_from_trapframe  {
    () => {
        r#"
            ld ra, 0(a0)
            ld sp, 8(a0)
            ld gp, 16(a0)
            ld tp, 24(a0)
            ld t0, 32(a0)
            ld t1, 40(a0)
            ld t2, 48(a0)
            ld s0, 56(a0)
            ld s1, 64(a0)
            ld a1, 80(a0)
            ld a2, 88(a0)
            ld a3, 96(a0)
            ld a4, 104(a0)
            ld a5, 112(a0)
            ld a6, 120(a0)
            ld a7, 128(a0)
            ld s2, 136(a0)
            ld s3, 144(a0)
            ld s4, 152(a0)
            ld s5, 160(a0)
            ld s6, 168(a0)
            ld s7, 176(a0)
            ld s8, 184(a0)
            ld s9, 192(a0)
            ld s10, 200(a0)
            ld s11, 208(a0)
            ld t3, 216(a0)
            ld t4, 224(a0)
            ld t5, 232(a0)
            ld t6, 240(a0)
        
            # do this last as a0 holds address to trapframe
            ld a0, 72(a0)
        "#
    };
}

/// expects pointer to process trapframe as a0, and actual a0 value in sscratch
macro_rules! save_user_registers_in_trapframe {
    () => {
        r#"
            sd sp, 8(a0)
            sd tp, 24(a0)

            ld sp, 256(a0) # kernel sp
            ld tp, 264(a0) # hartid

            sd ra, 0(a0)
            sd gp, 16(a0)
            sd t0, 32(a0)
            sd t1, 40(a0)
            sd t2, 48(a0)
            sd s0, 56(a0)
            sd s1, 64(a0)
            sd a1, 80(a0)
            sd a2, 88(a0)
            sd a3, 96(a0)
            sd a4, 104(a0)
            sd a5, 112(a0)
            sd a6, 120(a0)
            sd a7, 128(a0)
            sd s2, 136(a0)
            sd s3, 144(a0)
            sd s4, 152(a0)
            sd s5, 160(a0)
            sd s6, 168(a0)
            sd s7, 176(a0)
            sd s8, 184(a0)
            sd s9, 192(a0)
            sd s10, 200(a0)
            sd s11, 208(a0)
            sd t3, 216(a0)
            sd t4, 224(a0)
            sd t5, 232(a0)
            sd t6, 240(a0)

            # save a0
            csrr t0, sscratch
            sd t0, 72(a0) # a0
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
    restore_gp!(),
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

// This handler will get called if an interrupt happens while in user mode
global_asm!(
    "
.global _supervisor_user_interrupt_handler
.align 4
_supervisor_user_interrupt_handler:
    # save a0 as we'll now put trapframe addr into it
    csrw sscratch, a0
",
    load_trapframe_addr_into_a0!(),
    save_user_registers_in_trapframe!(),
    restore_gp!(),
    "
    call s_user_trap_handler
    # s_user_trap_handler should never return but if it does, this will just loop forever
_x:
    j _x
"
);
extern "C" {
    fn _supervisor_kernel_interrupt_handler() -> ();
    fn _supervisor_user_interrupt_handler() -> ();
}

pub fn run_process_for_slice(proc: &mut process::Process) {
    interrupts_off();

    let hart_exec = get_current_hart_exec();
    hart_exec.current_process = Some(proc);

    // switch to process page table
    vm::activate_process_page_table(proc);

    switch_to_kernel_thread(proc); // will return when kernel thread yields

    // once returned to main thread:
    vm::activate_kernel_page_table();
}

pub fn switch_to_user_mode() -> ! {
    interrupts_off();

    let proc = unsafe {
        get_current_hart_exec()
            .current_process
            .unwrap()
            .as_mut()
            .unwrap()
    };

    // while in user mode, use a different interrupt handler
    let handler_addr = addr_of_asm_user_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);

    // return to user mode with interrupts enabled
    s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));

    let kernel_sp = proc.memory.kernel_stack_start_virt_addr();
    let trapframe = proc.trapframe_mut();

    // set program counter
    s_csr::set_sepc(trapframe.pc as u64);

    // set kernel attrs
    trapframe.kernel_hartid = get_hartid() as usize;
    trapframe.kernel_sp = kernel_sp._as_usize();

    unsafe {
        asm!(
            load_trapframe_addr_into_a0!(),
            restore_user_registers_from_trapframe!(),
            "sret"
        );
    }

    loop {}
}

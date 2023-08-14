//! Supervisor mode trap handling

use core::arch::{asm, global_asm};

use crate::context_switch::{
    restore_kernel_gp, restore_registers_from_stack, save_registers_on_stack,
    supervisor_to_user_switch_and_sret, switch_hart_thread_context, user_to_supervisor_switch,
    ThreadContext, Trapframe,
};
use crate::kernel::{get_hartid, get_uart};
use crate::memory::{vm, VirtualAddress};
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

#[derive(Debug)]
pub struct ThreadInterruptsStatus {
    num_pauses: isize,
    prev_interrupts_enabled: bool,
}
impl ThreadInterruptsStatus {
    pub const fn empty() -> Self {
        // TODO: is it reasonable to default `prev_interrupts_enabled` to `true`?
        ThreadInterruptsStatus {
            num_pauses: 0,
            prev_interrupts_enabled: true,
        }
    }
}

#[inline]
unsafe fn get_current_thread_interrupts_status<'a>() -> *mut ThreadInterruptsStatus {
    let hart_exect = get_current_hart_exec();
    match (*hart_exect).current_process {
        None => &mut (*hart_exect).main_thread_interrupts_status as *mut _,
        Some((process, _)) => (*process).kernel_thread_interrupts_status_ptr(),
    }
}

#[inline]
// FIXME: for some reason, reading sstatus (and possinly other csr's) via a function produces a different (wrong)
// output than using an asm! block with the same instructions directly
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

    unsafe {
        let int_status = get_current_thread_interrupts_status();
        if (*int_status).num_pauses == 0 {
            (*int_status).prev_interrupts_enabled = old;
        }
        (*int_status).num_pauses += 1;
    }
}

pub fn unpause_interrupts() {
    if interrupts_enabled() {
        panic!("interrupts already enabled");
    }

    unsafe {
        let int_status = get_current_thread_interrupts_status();

        if (*int_status).num_pauses < 1 {
            panic!("invalid interrupts state");
        }

        (*int_status).num_pauses -= 1;

        if (*int_status).num_pauses == 0 && (*int_status).prev_interrupts_enabled {
            interrupts_on();
        }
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

// current execution data of the hart, which includes a user process, and context of main kernel thread (scheduler) on that hart
struct HartExecution {
    // TODO: replace pointer with ref
    // ProcessPollResult represents a return value of a single timeslice of `current_process` — usually whether the process completed, faulted, or should be scheduled again
    current_process: Option<(*mut process::Process, Option<process::ProcessPollResult>)>,
    main_thread_context: ThreadContext,
    main_thread_interrupts_status: ThreadInterruptsStatus,
}
impl HartExecution {
    const fn new() -> HartExecution {
        HartExecution {
            current_process: None,
            main_thread_context: ThreadContext::empty(),
            main_thread_interrupts_status: ThreadInterruptsStatus::empty(),
        }
    }
}

/// When process kernel thread returns, execution will resume from this point
pub fn switch_to_main_kernel_thread(slice_return: process::ProcessPollResult) {
    unsafe {
        let hart_exec = get_current_hart_exec();
        let mut proc_tuple = (*hart_exec).current_process.expect("no current process");
        let proc_ptr = proc_tuple.0;

        proc_tuple.1 = Some(slice_return);
        (*hart_exec).current_process = Some(proc_tuple);

        if interrupts_enabled() {
            println!("switch to main interruptable");
            loop {}
        }

        let thread_interrupts = (*proc_ptr).kernel_thread_interrupts_status_ptr();
        // FIXME: RUST WEIRD: weirdly, this does not seem to work properly, try this:
        // println!(
        //     "i {:?}, {:?}",
        //     (*thread_interrupts).num_pauses,
        //     (*thread_interrupts).num_pauses != 0
        // );
        // prints "1, true" and yet the conditional branch does not run
        if (*thread_interrupts).num_pauses != 0 {
            println!(
                "cannot hold process kernel thread locks across switches to main thread ({})",
                (*thread_interrupts).num_pauses
            );
            loop {}
        }

        let main_thread_context = &mut (*hart_exec).main_thread_context as *const _ as *mut _;
        let process_kernel_thread_context = (*proc_ptr).kernel_thread_context_ptr();

        switch_hart_thread_context(process_kernel_thread_context, main_thread_context);
    }
}

/// When main kernel thread returns, execution will resume from this point
pub fn switch_to_kernel_thread() {
    unsafe {
        let hart_exec = get_current_hart_exec();
        let proc_tuple = (*hart_exec).current_process.expect("no current process");
        let proc_ptr = proc_tuple.0;

        let main_thread_context = &mut (*hart_exec).main_thread_context as *const _ as *mut _;
        let process_kernel_thread_context = (*proc_ptr).kernel_thread_context_ptr();

        switch_hart_thread_context(main_thread_context, process_kernel_thread_context);
    }
}

static mut HART_EXECUTIONS: [HartExecution; QemuVirtMachine::HARTS] = [
    HartExecution::new(),
    HartExecution::new(),
    HartExecution::new(),
    HartExecution::new(),
];

fn get_current_hart_exec() -> *mut HartExecution {
    unsafe { &mut HART_EXECUTIONS[get_hartid() as usize] }
}

/// Gets called via assembly code if an interrupt occurs while running in U-mode
/// This one should never return
/// This runs on the user process's kernel thread, as opposed to the main hart's thread
#[no_mangle]
unsafe extern "C" fn s_user_trap_handler() -> ! {
    // Now that we're in the kernel, switch to kernel interrupt handler
    activate_kernel_interrupt_handler();

    let proc = get_current_process();
    // Save user program counter
    let tf = (*proc).trapframe_ptr();
    (*tf).pc = s_csr::sepc() as usize;

    let scause = s_csr::scause();

    match scause.trap() {
        STrap::Interrupt(int) => match int {
            // software interrupt means it's machine-level-forwarded timer interrupt
            s_csr::Interrupt::SupervisorSoft => {
                handle_clock_interrupt();

                // TODO: decide if we want to give up CPU now
                process::yield_to_scheduler();
            }
            s_csr::Interrupt::SupervisorExternal => handle_device_interrupt(),
            _ => println!("other user interrupt: {:?}", int),
        },
        STrap::Exception(exc) => match exc {
            s_csr::Exception::UserEnvCall => {
                // pc points at `ecall` instruction, but we want to return to the next instruction
                (*tf).pc += 4;

                // TODO: interrupts on?

                handle_syscall(proc);
            }
            _ => {
                process::fault(exc);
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
unsafe fn get_current_process_return_val() -> process::ProcessPollResult {
    (*get_current_hart_exec())
        .current_process
        .unwrap()
        .1
        .unwrap()
}

#[inline]
/// Panics if no current process
fn get_current_process<'a>() -> *mut process::Process {
    unsafe {
        (*get_current_hart_exec())
            .current_process
            .map(|cp| cp.0)
            .expect("no current process")
    }
}

#[inline]
fn set_current_process(process: &mut process::Process) {
    let hart_exec = get_current_hart_exec();
    unsafe {
        (*hart_exec).current_process = Some((process, None));
    }
}

#[inline]
/// Panics if no current process
fn unset_current_process() {
    let hart_exec = get_current_hart_exec();
    unsafe {
        assert!((*hart_exec).current_process.is_some());
        (*hart_exec).current_process = None;
    }
}

pub fn run_process_for_slice(proc: &mut process::Process) -> process::ProcessPollResult {
    interrupts_off();

    unsafe {
        let thread_interrupts = get_current_thread_interrupts_status();
        if (*thread_interrupts).num_pauses > 1 {
            println!(
            "scheduler thread cannot hold more than one lock (for the process itself), found: {} locks",
            (*thread_interrupts).num_pauses
        );
            loop {}
        }
    }

    set_current_process(proc);

    // switch to process page table
    vm::activate_process_page_table(proc);

    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    switch_to_kernel_thread(); // will return when kernel thread yields
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);

    let slice_ret = unsafe { get_current_process_return_val() };

    // once returned to main thread:
    unset_current_process();
    vm::activate_kernel_page_table();

    slice_ret
}

pub fn switch_to_user_mode() -> ! {
    interrupts_off();

    let proc = get_current_process();

    // while in user mode, use a different interrupt handler
    let handler_addr = addr_of_asm_user_interrupt_handler();
    let stvec = Tvec::new(TrapMode::Direct, handler_addr);
    s_csr::set_stvec(stvec);

    // return to user mode with interrupts enabled
    s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));

    let kernel_sp: VirtualAddress;
    let trapframe: *mut Trapframe;
    unsafe {
        kernel_sp = (*proc).memory().kernel_stack_start_virt_addr();
        trapframe = (*proc).trapframe_ptr();
    }

    // set program counter
    s_csr::set_sepc(unsafe { (*trapframe).pc as u64 });

    // set kernel attrs
    unsafe {
        (*trapframe).kernel_hartid = get_hartid() as usize;
        (*trapframe).kernel_sp = kernel_sp._as_usize();
    }

    unsafe {
        asm!(supervisor_to_user_switch_and_sret!());
    }

    loop {}
}

// Timer interrupts will come here via machine-mode handler, everything else will come here directly.
// Push all registers onto hart's kernel stack, call Rust handler, then restore registers and sret.
// It's important that this is 4-aligned as RISC-V uses the least two bits to encode other trap handler information
global_asm!(
    "
.global _supervisor_kernel_interrupt_handler
.align 4
_supervisor_kernel_interrupt_handler:",
    restore_kernel_gp!(),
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
",
    user_to_supervisor_switch!(),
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
#[inline]
fn addr_of_asm_kernel_interrupt_handler() -> u64 {
    _supervisor_kernel_interrupt_handler as *const u64 as u64
}

#[inline]
fn addr_of_asm_user_interrupt_handler() -> u64 {
    _supervisor_user_interrupt_handler as *const u64 as u64
}

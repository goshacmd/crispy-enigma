use alloc::boxed::Box;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::get_hartid;
use crate::memory::{PPN, vm};
use crate::riscv::s_csr::Exception as CPUException;

use super::{context_switch::Trapframe, hart::ProcessTrampolineKernelThread};

/// Represents the result of running a process for a single timeslice
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ProcessPollResult {
    Pending,              // should run again
    Completed(usize),     // exited - with code
    Failed(CPUException), // ran into a CPU fault
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProcessId(u64);
impl ProcessId {
    pub fn as_u64(&self) -> u64 {
        self.0
    }
}
impl core::fmt::Display for ProcessId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

pub(super) enum ProcessState {
    Runnable { inner: Box<ProcessRunnable> },
    Running { on_hart: u8 },
    Dead(ProcessTerminationCause),
}

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd)]
pub(super) enum ProcessTerminationCause {
    Exit(usize), // exit code
    Fault(CPUException),
}

fn get_next_pid() -> ProcessId {
    static NEXT_PID: AtomicU64 = AtomicU64::new(1);

    let next = NEXT_PID.fetch_add(1, Ordering::SeqCst);
    ProcessId(next)
}

pub struct Process {
    pub pid: ProcessId,
    pub(super) state: ProcessState,
}

impl Process {
    pub fn claim_runnable(&mut self) -> Box<ProcessRunnable> {
        assert!(
            matches!(self.state, ProcessState::Runnable { inner: _ }),
            "process already running, cannot claim"
        );
        match core::mem::replace(
            &mut self.state,
            ProcessState::Running {
                on_hart: get_hartid(),
            },
        ) {
            ProcessState::Runnable { inner } => inner,
            _ => unreachable!(),
        }
    }

    pub fn reclaim(&mut self, runnable: Box<ProcessRunnable>) {
        assert!(
            matches!(self.state, ProcessState::Running { on_hart: _ }),
            "process not running, cannot reclaim"
        );
        self.state = ProcessState::Runnable { inner: runnable }
    }

    pub fn mark_dead(&mut self, cause: ProcessTerminationCause) {
        assert!(
            matches!(self.state, ProcessState::Running { on_hart: _ }),
            "process not running, cannot mark dead"
        );
        self.state = ProcessState::Dead(cause);
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // TODO
        panic!("should not be happening yet");
        println!("dropped process pid={}", self.pid);
    }
}

pub struct ProcessRunnable {
    pub pid: ProcessId, // duplicates the one in Process
    memory: vm::ProcessVirtualMemory,
    trapframe: UnsafeCell<Trapframe>,
    kernel_trampoline_thread: ProcessTrampolineKernelThread,
}
impl ProcessRunnable {
    #[inline]
    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        self.trapframe.get()
    }

    #[inline]
    pub fn page_table_ppn(&self) -> PPN {
        self.memory.page_table_ppn()
    }

    #[inline]
    pub fn memory(&self) -> &vm::ProcessVirtualMemory {
        &self.memory
    }

    #[inline]
    pub(super) fn kernel_trampoline_thread(&self) -> &ProcessTrampolineKernelThread {
        &self.kernel_trampoline_thread
    }
}

// TODO: clean up memory if any stage of process creation fails
pub(super) fn create_process(program_code_buf: vm::PhysicalBuf<'_>) -> Process {
    let program = vm::Program::new(program_code_buf);
    let memory = vm::ProcessVirtualMemory::new_with_program(program)
        .expect("could not allocate memory for the process");

    let trapframe = UnsafeCell::new(Trapframe::with_pc_and_sp(
        memory.code_start_virt_addr().as_usize(),
        memory.stack_start_virt_addr().as_usize(),
    ));

    let kernel_trampoline_thread =
        ProcessTrampolineKernelThread::new(memory.kernel_stack_start_virt_addr());

    let pid = get_next_pid();

    let runnable = ProcessRunnable {
        pid,
        memory,
        trapframe,
        kernel_trampoline_thread,
    };

    Process {
        pid,
        state: ProcessState::Runnable {
            inner: Box::new(runnable),
        },
    }
}

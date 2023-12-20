use alloc::boxed::Box;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::memory::{vm, PhysicalAddress, PPN};
use crate::riscv::s_csr::Exception as CPUException;

use super::{context_switch::Trapframe, ProcessTrampolineKernelThread};

/// Represents the result of running a process for a single timeslice
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProcessPollResult {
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

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd)]
pub enum ProcessStatus {
    Runnable,
    Running,
    Dead(ProcessTerminationCause),
}

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd)]
pub enum ProcessTerminationCause {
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
    pub status: ProcessStatus,
    memory: vm::ProcessVirtualMemory,
    trapframe: Box<Trapframe>,
    kernel_trampoline_thread: ProcessTrampolineKernelThread,
}
impl Process {
    #[inline]
    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        self.trapframe.as_ref() as *const _ as *mut _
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
    pub fn kernel_trampoline_thread(&self) -> &ProcessTrampolineKernelThread {
        &self.kernel_trampoline_thread
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // TODO
        panic!("should not be happening yet");
        println!("dropped process pid={}", self.pid);
    }
}

// TODO: clean up memory if any stage of process creation fails
pub fn create_process(program_addr: PhysicalAddress, program_size: usize) -> Process {
    let program_code_buf = vm::PhysicalBuf::from_start_addr_and_len(program_addr, program_size);
    let program = vm::Program::new(program_code_buf);
    let mut memory = vm::ProcessVirtualMemory::new_with_program(program)
        .expect("could not allocate memory for the process");

    let mut trapframe = Box::new(Trapframe::empty_with_pc_and_sp(
        memory.code_start_virt_addr().as_usize(),
        memory.stack_start_virt_addr().as_usize(),
    ));
    memory.set_trapframe_ptr(trapframe.as_mut() as *mut _);

    let kernel_trampoline_thread =
        ProcessTrampolineKernelThread::new(memory.kernel_stack_start_virt_addr());

    Process {
        pid: get_next_pid(),
        status: ProcessStatus::Runnable,
        memory,
        trapframe,
        kernel_trampoline_thread,
    }
}

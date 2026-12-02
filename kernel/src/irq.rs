use crate::arch::get_hartid;
use crate::device::plic;
use crate::exec::context_switch::CPURegisters;
use crate::kernel::{handle_uart0_interrupt, handle_virtio0_interrupt};
use crate::platform::QemuVirtMachine;
use crate::riscv::s_csr;
use crate::time::record_tick_in_interrupt;
use crate::trap::RawTrapInfo;

#[derive(Clone, Copy, Debug)]
pub enum TrapCause {
    HandledTickInterrupt,
    HandledDeviceInterrupt,
    Exception(s_csr::Exception),
}

pub struct TrapInfo {
    pub regs: *mut CPURegisters,
    pub sepc: u64,
    pub sstatus: s_csr::Sstatus,
    pub stval: u64,
    pub cause: TrapCause,
}

pub fn uniformly_handle_device_and_clock_interrupts(raw_trap_info: RawTrapInfo) -> TrapInfo {
    let cause = match raw_trap_info.scause.trap() {
        s_csr::STrap::Interrupt(int) => match handle_interrupt(int) {
            InterruptResult::Handled => TrapCause::HandledDeviceInterrupt,
            InterruptResult::Tick => TrapCause::HandledTickInterrupt,
        },
        s_csr::STrap::Exception(exc) => TrapCause::Exception(exc),
    };
    TrapInfo {
        regs: raw_trap_info.regs,
        sepc: raw_trap_info.sepc,
        sstatus: raw_trap_info.sstatus,
        stval: raw_trap_info.stval,
        cause,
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

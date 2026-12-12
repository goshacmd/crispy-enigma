//! Machine-mode entry point

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;

use crate::riscv::{
    m_csr::{self, TrapMode, Tvec},
    mret, s_csr,
};
use crate::{kernel, memory::PhysicalAddress, platform::QemuVirtMachine};

global_asm!(
    "
.section .text.init

.global _entry
_entry:
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop

    csrw satp, zero

    csrr t0, mhartid

    // stack per hart
    la sp, _stack_start
    lui a0, %hi(_hart_stack_size)
    add a0, a0, %lo(_hart_stack_size)
    addi t1, t0, 1
    mul a0, a0, t1
    add sp, sp, a0 // final sp = _stack_start + ((1 + hartid) * _hart_stack_size), since sp decreases when pushing
    add s0, sp, zero // set frame pointer
    csrr a0, mhartid // restore a0=hartid

    call _machine_start
_spin:
    j _spin
"
);

global_asm!(
    "
.section .rodata
.balign 8

.global _TEXT_END
_TEXT_END: .dword _text_end

.global _STACK_START
_STACK_START: .dword _stack_start

.global _STACK_END
_STACK_END: .dword _stack_end

.global _INTERRUPT_STACK_START
_INTERRUPT_STACK_START: .dword _interrupt_stack_start

.global _HART_INTERRUPT_STACK_SIZE
_HART_INTERRUPT_STACK_SIZE: .dword _hart_interrupt_stack_size

.global _HEAP_START
_HEAP_START: .dword _heap_start

.global _MEMORY_START
_MEMORY_START: .dword _memory_start
"
);

// TODO: machine interrupt handler (+ separate stack?) to let supervisor set & reset timer programmatically/on demand

#[unsafe(no_mangle)]
extern "C" fn _machine_start(_hartid: u64, fdt: *const u8) -> ! {
    unsafe {
        // set machine previous privilege mode to supervisor, for mret to know which mode to return to
        m_csr::set_mstatus(m_csr::mstatus().set_mpp(m_csr::MPP::Supervisor));

        // disable paging, for now
        s_csr::set_satp(s_csr::Satp::off());

        // delegate all interrupts to supervisor mode
        m_csr::set_medeleg(m_csr::Minterrupts::all());
        m_csr::set_mideleg(m_csr::Minterrupts::all());
        s_csr::set_sie(
            s_csr::sie()
                .set_supervisor_external(true)
                .set_supervisor_soft(true)
                .set_supervisor_timer(true),
        );

        m_csr::set_mepc(kernel::kmain as *const fn() as u64);

        // TODO: proper fn wrappers for these isntructions
        // FIXME: why is this needed?
        asm!("csrw pmpaddr0, {addr}", "csrw pmpcfg0, {cfg}", addr =  in(reg) 0x3fffffffffffff_u64, cfg = in(reg) 0xf);

        let hartid = m_csr::mhartid();
        // save hartid into `tp` register for use in supervisor mode
        asm!("add tp, zero, {hartid}", hartid = in(reg) hartid);

        set_up_timer_interrupts();

        // set arg0=hartid, arg1=fdt ptr so that `kmain` can read that
        asm!("
            move a0, {hartid}
            move a1, {fdt}
        ", hartid = in(reg) hartid, fdt = in(reg) fdt);

        mret();
    }

    #[allow(unreachable_code)]
    loop {}
}

pub const TICKS_PER_SEC: usize = 10;

/// Scratch area 5 slots per hart for machine timer interrupts

struct TimerScratch([UnsafeCell<[u64; 5]>; QemuVirtMachine::HARTS]);
impl TimerScratch {
    const fn empty() -> Self {
        TimerScratch([const { UnsafeCell::new([0, 0, 0, 0, 0]) }; QemuVirtMachine::HARTS])
    }

    unsafe fn get_unchecked(&self) -> &UnsafeCell<[u64; 5]> {
        &self.0[unsafe { m_csr::mhartid() } as usize]
    }
}
unsafe impl Sync for TimerScratch {}
static TIMER_SCRATCH: TimerScratch = TimerScratch::empty();

/// Asks the CPU to send timer interrupts, each hart should perform this.
/// On RISC-V, they can only be set up in machine mode, and they arrive in machine mode.
/// The handler (defined later) will turn them into supervisor mode software interrupts so that the kernel can handle them
fn set_up_timer_interrupts() {
    unsafe {
        let hartid = m_csr::mhartid();

        const INTERVAL_CYCLES: u64 = 1_000_000; // => about 0.1 second in QEMU
        clint_ask_for_timer(hartid, clint_read_cycles_since_boot() + INTERVAL_CYCLES);

        // scratch area is used as follows:
        // [0..2] - space for handler to save registers
        // [3] - address of CLINT MTIMECMP register
        // [4] - interval between interrupts (in cycles)
        let scratch = TIMER_SCRATCH.get_unchecked().as_mut_unchecked();
        scratch[3] = clint_mtimecmp_register_addr(hartid).as_u64();
        scratch[4] = INTERVAL_CYCLES;
        m_csr::set_mscratch(scratch as *mut [u64; 5] as u64);

        let handler_addr = addr_of_machine_timer_handler();
        // set up machine mode interrupt handler
        m_csr::set_mtvec(Tvec::new(TrapMode::Direct, handler_addr));

        // enable machine mode interrupts
        m_csr::set_mstatus(m_csr::mstatus().set_mie(true));

        // enable machine mode timer interrupts
        m_csr::set_mie(m_csr::mie().set_machine_timer(true));
    }
}

#[inline]
fn addr_of_machine_timer_handler() -> u64 {
    _machine_timer_handler as *const u64 as u64
}

// Interrupt handler has to be in assembly so that it can avoid polluting registers
// It does not handle the interrupt per se, it merely reacts to timer interrupts by
// triggering supervisor-level interrupts as well
// We're only expecting timer interrupts here
// TODO: or can it be handled in higher-level code? See https://github.com/sgmarz/osblog/blob/76715da537e8d07e305d1c76faa925b58579291b/risc_v/src/trap.rs
global_asm!(
    "
.global _machine_timer_handler
.align 4
_machine_timer_handler:
    # set up as [u64; 5], but since we're in u8 territory, idx*8
    # save a1-a3 temporarily, will restore before returning
    csrrw a0, mscratch, a0
    sd a1, 0(a0)
    sd a2, 8(a0)
    sd a3, 16(a0)

    # schedule next timer interrupt based on scratch
    ld a1, 24(a0) # scratch[3] = CLINT register address
    ld a2, 32(a0) # scratch[4] = interval
    ld a3, 0(a1)
    add a3, a3, a2
    sd a3, 0(a1)

    # trigger supervisor software interrupt after this handler mret's
    li a1, 2
    csrw sip, a1

    # restore registers
    ld a3, 16(a0)
    ld a2, 8(a0)
    ld a1, 0(a0)
    csrrw a0, mscratch, a0

    mret
"
);
unsafe extern "C" {
    fn _machine_timer_handler();
}

const CLINT_MTIMECMP_OFFSET: usize = 0x4000;

#[inline]
fn clint_mtimecmp_register_addr(hartid: u64) -> PhysicalAddress {
    QemuVirtMachine::CLINT
        .offset_by(CLINT_MTIMECMP_OFFSET)
        .offset_by(8 * (hartid as usize))
}

#[inline]
fn clint_ask_for_timer(hartid: u64, cycles: u64) {
    unsafe {
        clint_mtimecmp_register_addr(hartid)
            .as_u64_ptr_mut()
            .write_volatile(cycles);
    }
}

const CLINT_MTIME_OFFSET: usize = 0xBFF8; // can read cycles from boot here
#[inline]
fn clint_read_cycles_since_boot() -> u64 {
    unsafe {
        QemuVirtMachine::CLINT
            .offset_by(CLINT_MTIME_OFFSET)
            .as_u64_ptr_mut()
            .read_volatile()
    }
}

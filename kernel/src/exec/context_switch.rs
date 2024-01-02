//! Utilities to context-switch between different threads as well as between user and supervisor modes

use core::arch::global_asm;

use crate::memory::VirtualAddress;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
/// Describes the registers that are preserved when kernel threads yield to each other.
pub struct KernelThreadYieldContext {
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
impl KernelThreadYieldContext {
    pub const fn empty() -> Self {
        KernelThreadYieldContext {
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

    pub fn with_ra_and_sp(ra: fn() -> !, sp: VirtualAddress) -> Self {
        let mut ctx = KernelThreadYieldContext::empty();
        ctx.ra = ra as usize;
        ctx.sp = sp.as_usize();
        ctx
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CPURegisters {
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
}
impl CPURegisters {
    #[inline]
    pub fn empty() -> Self {
        CPURegisters {
            ra: 0,
            sp: 0,
            gp: 0,
            tp: 0,
            t0: 0,
            t1: 0,
            t2: 0,
            s0: 0,
            s1: 0,
            a0: 0,
            a1: 0,
            a2: 0,
            a3: 0,
            a4: 0,
            a5: 0,
            a6: 0,
            a7: 0,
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
            t3: 0,
            t4: 0,
            t5: 0,
            t6: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug)]
pub struct NewTrapframe {
    pub regs: CPURegisters,
    pub pc: usize,
}
impl NewTrapframe {
    pub fn with_pc_and_sp(pc: usize, sp: usize) -> Self {
        let mut regs = CPURegisters::empty();
        regs.sp = sp;
        NewTrapframe { regs, pc }
    }
}

/// Describes the registers of user process are preserved & restored when switching between user process and kernel interrupt handler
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

    pub pc: usize,               // 248
    pub kernel_thread_sp: usize, // 256
    pub hartid: usize,           // 264
}
impl Trapframe {
    #[inline]
    pub fn empty() -> Self {
        Trapframe {
            ra: 0,
            sp: 0,
            gp: 0,
            tp: 0,
            t0: 0,
            t1: 0,
            t2: 0,
            s0: 0,
            s1: 0,
            a0: 0,
            a1: 0,
            a2: 0,
            a3: 0,
            a4: 0,
            a5: 0,
            a6: 0,
            a7: 0,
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
            t3: 0,
            t4: 0,
            t5: 0,
            t6: 0,
            pc: 0,
            kernel_thread_sp: 0,
            hartid: 0,
        }
    }

    #[inline]
    pub fn empty_with_pc_and_sp(pc: usize, sp: usize) -> Self {
        let mut tf = Trapframe::empty();
        tf.pc = pc;
        tf.sp = sp;
        tf
    }
}

#[inline]
pub unsafe fn yield_hart_to_kernel_thread(
    old: *mut KernelThreadYieldContext,
    new: *const KernelThreadYieldContext,
) {
    unsafe { _switch_hart_kernel_thread_yield_context(old, new) };
}

#[inline]
pub unsafe fn restore_kernel_thread(dest: *mut KernelThreadYieldContext) {
    unsafe { _switch_hart_kernel_thread_yield_context_without_saving(dest) }
}

// performs context switch between kernel threads (usually between main thread of a hart & a kernel thread of a user process)
// swaps `ra`, `sp`, and `s0`-`s11`; `gp` does not need to be saved since threads of the same program share it
// a0 - old
// a1 - new
global_asm!(
    "
.global _switch_hart_kernel_thread_yield_context
_switch_hart_kernel_thread_yield_context:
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

.global _switch_hart_kernel_thread_yield_context_without_saving
_switch_hart_kernel_thread_yield_context_without_saving:
    ld ra, 0(a0)
    ld sp, 8(a0)
    ld s0, 16(a0)
    ld s1, 24(a0)
    ld s2, 32(a0)
    ld s3, 40(a0)
    ld s4, 48(a0)
    ld s5, 56(a0)
    ld s6, 64(a0)
    ld s7, 72(a0)
    ld s8, 80(a0)
    ld s9, 88(a0)
    ld s10, 96(a0)
    ld s11, 104(a0)

    ret
"
);
extern "C" {
    fn _switch_hart_kernel_thread_yield_context(
        old: *mut KernelThreadYieldContext,
        new: *const KernelThreadYieldContext,
    );

    fn _switch_hart_kernel_thread_yield_context_without_saving(dest: *mut KernelThreadYieldContext);
}

// when switching from user process to kernel (via interrupts), we should restore `gp` register
// it does not change across kernel threads so it doesn't make sense to save it in trapframe or hart context structures
macro_rules! restore_kernel_gp {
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
            sd gp, 16(sp)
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
        r#"
            li a0, 0x3000000000 // pointer to trapframe
            ld a0, 0(a0) // load trapframe addr from pointer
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

            ld sp, 256(a0) # kernel thread sp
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

// TODO: handle the fact that `tp` register might have been changed by the user process
// expects traphandler stack start address to be in `sscratch`
// TODO: how will this work with nested trap handlers? if sp is always reset
macro_rules! switch_to_trap_stack_and_push_registers_onto_stack {
    () => {
        r#"
            csrrw sp, sscratch, sp # swap sp and sscratch

            # make room on stack
            addi sp, sp, -256

            # save registers on stack
            sd ra, 0(sp)

            # fetch sp from sscratch into the now-free ra slot and push onto stack
            csrr ra, sscratch
            sd ra, 8(sp)

            sd gp, 16(sp)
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

            # make arg0 = ptr to CPURegisters
            addi a0, sp, 0

            # restore tp from initial stack start
            ld tp, 264(sp)

            # restore sscratch
            addi a1, sp, 256
            csrw sscratch, a1

            addi sp, sp, -8
        "#
    };
}

// call this when switching from user mode to supervisor mode in an interrupt handler
// FIXME: assumes user code does not override `tp`
macro_rules! user_to_supervisor_switch {
    () => {
        concat!(
            r#"
                # save a0 as we'll now put trapframe addr into it
                csrw sscratch, a0
            "#,
            $crate::exec::context_switch::load_trapframe_addr_into_a0!(),
            $crate::exec::context_switch::save_user_registers_in_trapframe!(),
            $crate::exec::context_switch::restore_kernel_gp!(),
        )
    };
}

// call this when switching to user mode - this will also sret so you need to make sure to set `sepc` and others
macro_rules! supervisor_to_user_switch_and_sret {
    () => {
        concat!(
            $crate::exec::context_switch::load_trapframe_addr_into_a0!(),
            $crate::exec::context_switch::restore_user_registers_from_trapframe!(),
            "sret"
        )
    };
}

pub(crate) use {
    load_trapframe_addr_into_a0, restore_kernel_gp, restore_registers_from_stack,
    restore_user_registers_from_trapframe, save_registers_on_stack,
    save_user_registers_in_trapframe, supervisor_to_user_switch_and_sret,
    switch_to_trap_stack_and_push_registers_onto_stack, user_to_supervisor_switch,
};

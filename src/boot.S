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

  call _machine_start
_spin:
  j _spin

  // TODO: do we even need to clear BSS at all?

#   bnez t0, non_boostrapping_hart // park other harts

#   // clear bss
#   la a0, _bss_start
#   la a1, _bss_end
#   bgeu a0, a1, no_bss
# bss_clear_loop:
#   sd zero, (a0)
#   addi a0, a0, 8
#   bltu a0, a1, bss_clear_loop
# no_bss:
#   call _start

# // park non-boostrapping harts (aka hartid!=0) and let hart 0 initialize everything first
# non_boostrapping_hart:
#   wfi
#   j non_boostrapping_hart
#   // TODO: init other harts

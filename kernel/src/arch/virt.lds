/* see https://github.com/sgmarz/osblog/blob/master/risc_v/src/lds/virt.lds */
/* see also https://github.com/rust-embedded/riscv-rt/blob/master/link.x */
/* https://mcyoung.xyz/2021/06/01/linker-script/ */
/* https://github.com/tock/tock/blob/master/boards/kernel_layout.ld */

OUTPUT_ARCH( "riscv" )
ENTRY ( _entry )

PROVIDE(_hart_stack_size = 16K);
PROVIDE(_hart_interrupt_stack_size = 8K);
PROVIDE(_max_hart_id = 4);

MEMORY
{
  RAM (wxa) : ORIGIN = 0x80000000, LENGTH = 256M
}

PHDRS
{
  text PT_LOAD;
  data PT_LOAD;
  bss PT_LOAD;
}

SECTIONS
{
  .text : ALIGN(4) {
    PROVIDE(_text_start = .);
    *(.text.init) *(.text .text.*)
    . = ALIGN(4K);
    PROVIDE(_text_end = .);
  } >RAM AT>RAM :text

  PROVIDE(__global_pointer$ = .);

  .rodata : ALIGN(4) {
    PROVIDE(_rodata_start = .);
    *(.rodata .rodata.*)
    PROVIDE(_rodata_end = .);
  } >RAM AT>RAM :text

  .data : ALIGN(4) {
    PROVIDE(_data_start = .);
    *(.sdata .sdata.*) *(.data .data.*)
    PROVIDE(_data_end = .);
  } >RAM AT>RAM :data

  .bss : ALIGN(4) {
    PROVIDE(_bss_start = .);
    *(.sbss .sbss.*) *(.bss .bss.*)
    PROVIDE(_bss_end = .);
  } >RAM AT>RAM :bss

  .stack (NOLOAD) : ALIGN(4K) {
    PROVIDE(_stack_start = .);
    . += (_max_hart_id + 1) * _hart_stack_size;
    PROVIDE(_stack_end = .);
  } >RAM AT>RAM

  .interrupt_stack (NOLOAD): ALIGN(4K) {
    PROVIDE(_interrupt_stack_start = .);
    . += (_max_hart_id + 1) * _hart_interrupt_stack_size;
    PROVIDE(_interrupt_stack_end = .);
  }

  .heap (NOLOAD) : ALIGN(4K) {
    PROVIDE(_heap_start = .);
    /* . = ABSOLUTE(_memory_end); */
    . = _memory_end;
    . = ALIGN(4K);
    PROVIDE(_heap_end = .);
  } >RAM AT>RAM

  PROVIDE(_memory_start = ORIGIN(RAM));
  PROVIDE(_memory_end = ORIGIN(RAM) + LENGTH(RAM) - 2M); /* FIXME: why does it not work without the subtraction? */
}
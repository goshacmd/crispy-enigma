.section .rodata

.global _TEXT_END
_TEXT_END: .dword _text_end

.global _STACK_START
_STACK_START: .dword _stack_start

.global _STACK_END
_STACK_END: .dword _stack_end

.global _HEAP_START
_HEAP_START: .dword _heap_start

.global _HEAP_END
_HEAP_END: .dword _heap_end

INCLUDE memory.x
ENTRY(fixture)
SECTIONS {
  .vector_table : { KEEP(*(.vector_table)); } > FLASH
  .text _stext : { *(.text*); } > FLASH
  .rodata : { *(.rodata*); } > FLASH
  .data : { *(.data*); } > RAM AT> FLASH
  .bss (NOLOAD) : { *(.bss*); } > RAM
  .uninit (NOLOAD) : { *(.uninit*); __euninit = .; } > RAM
  .scratch8 (NOLOAD) : { *(.scratch8); } > SRAM8
  .scratch9 (NOLOAD) : { *(.scratch9); } > SRAM9
}
_stack_start = ORIGIN(RAM) + LENGTH(RAM);
ASSERT(ADDR(.text) % ALIGNOF(.text) == 0, "text alignment regression");
ASSERT(ADDR(.text) == _stext, "text symbol regression");

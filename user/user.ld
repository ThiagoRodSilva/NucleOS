/* Programa de usuario: endereço fixo alto (regiao canonica de usuario) */
OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

SECTIONS
{
  . = 0x0000100000000000;
  .text : { *(.text .text.*) }
  . = ALIGN(16);
  .rodata : { *(.rodata .rodata.*) }
  . = ALIGN(16);
  .data : { *(.data .data.*) }
  . = ALIGN(16);
  .bss : { *(.bss .bss.*) }
  /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) *(.interp) }
}
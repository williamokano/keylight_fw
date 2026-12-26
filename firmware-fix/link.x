/* Coloca nosso código no fim da imagem SDRAM, no endereço que o patcher reserva.
   STUB_BASE = 0x30088000 (logo após o fim da imagem original, 0x30087E35). */
ENTRY(reconnect_followup)

SECTIONS
{
  . = 0x30088000;

  .text : {
    KEEP(*(.text.reconnect_followup))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
  }

  /DISCARD/ : {
    *(.ARM.exidx*)
    *(.ARM.extab*)
    *(.eh_frame*)
    *(.comment)
    *(.debug*)
  }
}

/* Place our code at the end of the SDRAM image, at the address the patcher reserves.
   STUB_BASE = 0x30088000 (just past the original image end, 0x30087E35). */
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

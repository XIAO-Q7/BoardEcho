ENTRY(_start)

MEMORY
{
    /* ESP32-S3 IRAM (0x40378000) aliases DRAM (0x3FC88000); keep physical ranges disjoint */
    IRAM (rx)  : ORIGIN = 0x40378000, LENGTH = 32K
    DRAM (rwx) : ORIGIN = 0x3FC90000, LENGTH = 64K
}

_estack = ORIGIN(DRAM) + LENGTH(DRAM);

SECTIONS
{
    .text :
    {
        *(.literal*)
        *(.text.start)
        *(.text*)
        . = ALIGN(4);
    } > IRAM

    .rodata :
    {
        *(.rodata*)
        . = ALIGN(4);
    } > DRAM

    .data :
    {
        *(.data*)
        . = ALIGN(4);
    } > DRAM

    .bss (NOLOAD) :
    {
        _sbss = .;
        *(.bss*)
        *(COMMON)
        . = ALIGN(4);
        _ebss = .;
    } > DRAM
}

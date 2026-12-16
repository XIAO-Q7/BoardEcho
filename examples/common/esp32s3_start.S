/* Minimal freestanding Xtensa LX7 (ESP32-S3) RAM-ELF startup (Apache-2.0 / MIT). */
.section .text.start,"ax"
.global _start
.align 4
_start:
    movi a1, _estack
    /* Zero .bss */
    movi a2, _sbss
    movi a3, _ebss
    movi a4, 0
1:
    bgeu a2, a3, 2f
    s32i a4, a2, 0
    addi a2, a2, 4
    j 1b
2:
    call0 main
3:
    j 3b

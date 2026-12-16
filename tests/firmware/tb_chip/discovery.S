/* arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -nostdlib -Wl,-Ttext=0x08000000,-e,reset
 * Strip to raw vectors with arm-none-eabi-objcopy -O binary -j .text. */
.syntax unified
.thumb
.section .text
.word 0x20020000, reset
.global reset
.thumb_func
reset:
    ldr r4, =0x10000000
    ldr r0, =0xe0042000
    ldr r1, [r0]
    str r1, [r4]
    ldr r0, =0x1fff7a22
    ldrh r1, [r0]
    str r1, [r4, #4]
    ldr r0, =0x40023800
    movs r1, #9
    str r1, [r0, #0x30]  /* GPIOA and GPIOD */
    mov r1, #0x20000
    str r1, [r0, #0x40]  /* USART2 */
    ldr r0, =0x40020c00
    mov r1, #0x1000000
    str r1, [r0]
    mov r1, #0x1000
    str r1, [r0, #0x18]
    ldr r0, =0x40004400
    movs r1, #16
    str r1, [r0, #8]
    ldr r1, =0x2008
    str r1, [r0, #12]
    adr r2, message
next:
    ldrb r1, [r2], #1
    cbz r1, flush
wait_tx:
    ldr r3, [r0]
    tst r3, #128
    beq wait_tx
    str r1, [r0, #4]
    b next
flush:
    ldr r3, [r0]
    tst r3, #64
    beq flush
    ldr r0, =0x40020010
    ldr r1, [r0]
    str r1, [r4, #8]
    bkpt #0
    b .
.balign 4
message: .asciz "F407OK\n"

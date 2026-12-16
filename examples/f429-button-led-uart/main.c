/* BoardEcho Example: STM32F429ZI Button / LED / UART Starter (Apache-2.0 / MIT).
 * Polls ordinary GPIO registers and USART1 without simulator calls or semihosting.
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include <stdint.h>

#define REG(addr) (*(volatile uint32_t *)(addr))
#define MODE(base, pin, mode) \
    (REG(base) = (REG(base) & ~(3u << (2u * (pin)))) | ((mode) << (2u * (pin))))

volatile uint32_t hits;

__attribute__((noinline)) void button_pressed(void) { ++hits; }

void reset_handler(void) {
    REG(0x40023830u) |= 14u;       /* RCC_AHB1ENR: GPIOB | GPIOC | GPIOD */
    MODE(0x40020800u, 13u, 0u);    /* PC13 (B1) input */
    MODE(0x40020400u, 0u, 1u);     /* PB0 (LD1) output */
    MODE(0x40020C00u, 0u, 0u);     /* PD0 optional switch input */
    MODE(0x40020C00u, 1u, 1u);     /* PD1 optional auxiliary LED output */

    REG(0x40023844u) |= 16u;       /* RCC_APB2ENR: USART1 */
    REG(0x40011008u) = 16u;        /* USART1_BRR */
    REG(0x4001100Cu) = 0x200Cu;    /* USART1_CR1: UE | TE | RE */
    REG(0x40011004u) = 'F';        /* USART1_DR: boot marker */

    for (;;) {
        uint32_t pressed = (REG(0x40020810u) >> 13u) & 1u;
        if (pressed) button_pressed();
        REG(0x40020414u) = pressed;
        REG(0x40020C14u) = (REG(0x40020C10u) & 1u) << 1u;
    }
}

__attribute__((used, section(".vectors")))
const uintptr_t vectors[] = { 0x20010000u, (uintptr_t)reset_handler };

/* BoardEcho Example: STM32U585CI Button / LED / UART Starter (Apache-2.0 / MIT).
 * Polls active-low PA0 (KEY) and drives active-low PC13 (LED) + USART1.
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m33 -mthumb)
 */
#include <stdint.h>

#define REG(addr) (*(volatile uint32_t *)(addr))
#define MODE(base, pin, mode) \
    (REG(base) = (REG(base) & ~(3u << (2u * (pin)))) | ((mode) << (2u * (pin))))

volatile uint32_t hits;

__attribute__((noinline)) void button_pressed(void) { ++hits; }

void reset_handler(void) {
    REG(0x46020C8Cu) |= 5u;        /* RCC_AHB2ENR1: GPIOA | GPIOC */
    MODE(0x42020000u, 0u, 0u);     /* PA0 (KEY) input */
    REG(0x4202000Cu) |= 1u;        /* PA0 internal pull-up (active-low key) */
    MODE(0x42020800u, 13u, 1u);    /* PC13 (LED) output */

    REG(0x46020CA4u) |= (1u << 14);/* RCC_APB2ENR: USART1 */
    REG(0x4001380Cu) = 16u;        /* USART1_BRR */
    REG(0x40013800u) = 13u;        /* USART1_CR1: UE | RE | TE */
    REG(0x40013828u) = 'U';        /* USART1_TDR: boot marker */

    for (;;) {
        uint32_t key = REG(0x42020010u) & 1u;
        REG(0x42020814u) = key << 13u;
        if (!key) button_pressed();
    }
}

__attribute__((used, section(".vectors")))
const uintptr_t vectors[] = { 0x20010000u, (uintptr_t)reset_handler };

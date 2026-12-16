/* BoardEcho Example: Ecosystem Extension — STM32F407VG Chip Pack + WASI Pulse Counter Plugin.
 * Runs on the dynamically imported `stm32f407vg.chip.toml` Discovery chip pack and
 * interacts with the community `pulse_counter.part.wasm` WASI part plugin:
 *   - Drives periodic clean rising pulses on gpiod.0 -> pc0.IN
 *   - Reads pc0.ALARM back on gpiod.1 and lights Discovery red LED (LD5, gpiod.14)
 *   - Holding Discovery user button B1 (gpioa.0) asserts gpiod.2 -> pc0.RST
 *   - Logs pulse count & alarm transitions over USART2 (APB1)
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include "../common/stm32f429.h"

/* STM32F407VG USART2 (APB1 @ 0x40004400) */
#define USART2_BASE 0x40004400u
#define USART2_SR   REG32(USART2_BASE + 0x00u)
#define USART2_DR   REG32(USART2_BASE + 0x04u)
#define USART2_BRR  REG32(USART2_BASE + 0x08u)
#define USART2_CR1  REG32(USART2_BASE + 0x0Cu)

static void usart2_init(void) {
    RCC_APB1ENR |= (1u << 17); /* USART2 */
    USART2_BRR = 16u;
    USART2_CR1 = (1u << 13) | (1u << 3) | (1u << 2);
}

static void usart2_putc(char c) {
    while ((USART2_SR & (1u << 7)) == 0u) {}
    USART2_DR = (uint8_t)c;
}

static void usart2_puts(const char *s) {
    while (*s) usart2_putc(*s++);
}

static void usart2_puti(int32_t v) {
    char buf[16];
    int n = 0;
    uint32_t u = (v < 0) ? (uint32_t)(-v) : (uint32_t)v;
    if (v < 0) usart2_putc('-');
    do { buf[n++] = (char)('0' + (u % 10u)); u /= 10u; } while (u > 0u);
    while (n > 0) usart2_putc(buf[--n]);
}

int main(void) {
    RCC_AHB1ENR |= (1u << 0) | (1u << 3); /* GPIOA | GPIOD */
    gpio_mode(GPIOA_BASE, 0, 0);  /* PA0: Discovery B1 button */
    gpio_mode(GPIOD_BASE, 0, 1);  /* PD0 -> pc0.IN pulse output */
    gpio_mode(GPIOD_BASE, 1, 0);  /* PD1 <- pc0.ALARM input */
    gpio_mode(GPIOD_BASE, 2, 1);  /* PD2 -> pc0.RST active-high reset */
    gpio_mode(GPIOD_BASE, 12, 1); /* PD12: LD4 green (pulse heartbeat) */
    gpio_mode(GPIOD_BASE, 13, 1); /* PD13: LD3 orange (reset active) */
    gpio_mode(GPIOD_BASE, 14, 1); /* PD14: LD5 red (ALARM asserted) */
    gpio_mode(GPIOD_BASE, 15, 1); /* PD15: LD6 blue */

    gpio_set(GPIOD_BASE, 0, 0);
    gpio_set(GPIOD_BASE, 2, 0);

    usart2_init();
    usart2_puts("F407VG + WASI pulse_counter demo ready (USART2)\r\n");

    uint32_t sent = 0;
    int last_alarm = -1;

    for (;;) {
        int rst = (int)(GPIO_IDR(GPIOA_BASE) & 1u);
        gpio_set(GPIOD_BASE, 2, rst);
        gpio_set(GPIOD_BASE, 13, rst);

        /* Emit one clean rising pulse on PD0 -> pc0.IN */
        gpio_set(GPIOD_BASE, 0, 1);
        gpio_set(GPIOD_BASE, 12, 1);
        delay_cycles(40000u);
        gpio_set(GPIOD_BASE, 0, 0);
        gpio_set(GPIOD_BASE, 12, 0);
        delay_cycles(40000u);
        sent++;

        int alarm = (int)((GPIO_IDR(GPIOD_BASE) >> 1u) & 1u);
        gpio_set(GPIOD_BASE, 14, alarm);
        gpio_set(GPIOD_BASE, 15, (sent & 1u) != 0u);

        if (alarm != last_alarm || (sent % 5u) == 0u) {
            usart2_puts("pulses=");
            usart2_puti((int32_t)sent);
            usart2_puts(alarm ? " ALARM=HIGH\r\n" : " ALARM=low\r\n");
            last_alarm = alarm;
        }
    }
}

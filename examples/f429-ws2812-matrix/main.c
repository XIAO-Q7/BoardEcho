/* BoardEcho Example: STM32F429ZI WS2812B 8x8 RGB LED Matrix (Apache-2.0 / MIT).
 * Drives a 64-LED (8x8) WS2812B matrix on gpiod.2 using cycle-exact Thumb inline
 * assembly at 16 MHz (T0H = 375 ns, T1H = 812.5 ns, period = 1250 ns -> zero
 * bad_timing warnings).
 *
 * Controls:
 *   - SW1 (gpiod.0): toggles Rainbow Plasma vs. Diagonal Wave pattern
 *   - B1  (gpioc.13): triggers bright white/gold ripple burst
 *   - USART1: logs frame count and active pattern
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include "../common/stm32f429.h"

#define MATRIX_W 8u
#define MATRIX_H 8u
#define NUM_LEDS (MATRIX_W * MATRIX_H)

static uint8_t grb_buf[NUM_LEDS * 3u];

/* Cycle-exact WS2812B bitstream transmitter at 16 MHz (62.5 ns / cycle).
 * Sends `len` bytes MSB-first on GPIOD pin 2 via GPIOD_BSRR. */
__attribute__((noinline))
static void ws2812_tx_buffer(const uint8_t *buf, uint32_t len) {
    uint32_t bsrr = GPIOD_BASE + 0x18u;
    uint32_t set_mask = (1u << 2);
    uint32_t clr_mask = (1u << (2 + 16));
    uint32_t byte_val = 0;
    uint32_t bit_cnt = 0;

    __asm__ volatile(
        "0:\n\t" /* outer byte loop */
        "cbz %[len], 4f\n\t"
        "ldrb %[b], [%[p]], #1\n\t"
        "lsls %[b], %[b], #24\n\t"
        "movs %[cnt], #8\n\t"
        "1:\n\t" /* inner bit loop: starts with rising edge */
        "str %[hi], [%[bsrr]]\n\t"     /* t = 0 cyc (0 ns) */
        "lsls %[b], %[b], #1\n\t"      /* t = 1 */
        "bcs 2f\n\t"                   /* t = 2 (0-bit falls through, 1-bit branches) */
        /* 0-bit: high for 6 cycles = 375 ns (valid 250..550 ns) */
        "nop\n\t"                      /* t = 3 */
        "nop\n\t"                      /* t = 4 */
        "nop\n\t"                      /* t = 5 */
        "str %[lo], [%[bsrr]]\n\t"     /* t = 6 -> falling edge */
        "nop\n\t"                      /* t = 7 */
        "nop\n\t"                      /* t = 8 */
        "nop\n\t"                      /* t = 9 */
        "nop\n\t"                      /* t = 10 */
        "nop\n\t"                      /* t = 11 */
        "nop\n\t"                      /* t = 12 */
        "nop\n\t"                      /* t = 13 */
        "nop\n\t"                      /* t = 14 */
        "nop\n\t"                      /* t = 15 */
        "nop\n\t"                      /* t = 16 */
        "b 3f\n\t"                     /* t = 17 */
        "2:\n\t"
        /* 1-bit: high for 13 cycles = 812.5 ns (valid 650..950 ns) */
        "nop\n\t"                      /* t = 3 */
        "nop\n\t"                      /* t = 4 */
        "nop\n\t"                      /* t = 5 */
        "nop\n\t"                      /* t = 6 */
        "nop\n\t"                      /* t = 7 */
        "nop\n\t"                      /* t = 8 */
        "nop\n\t"                      /* t = 9 */
        "nop\n\t"                      /* t = 10 */
        "nop\n\t"                      /* t = 11 */
        "nop\n\t"                      /* t = 12 */
        "str %[lo], [%[bsrr]]\n\t"     /* t = 13 -> falling edge */
        "nop\n\t"                      /* t = 14 */
        "nop\n\t"                      /* t = 15 */
        "nop\n\t"                      /* t = 16 */
        "nop\n\t"                      /* t = 17 */
        "3:\n\t"
        "subs %[cnt], %[cnt], #1\n\t"  /* t = 18 */
        "bne 1b\n\t"                   /* t = 19 -> next bit at t = 20 (1250 ns) */
        "subs %[len], %[len], #1\n\t"  /* inter-byte overhead: +5 cycles -> 1562 ns (valid 650..1850 ns) */
        "bne 0b\n\t"
        "4:\n\t"
        : [p] "+r"(buf), [len] "+r"(len), [b] "+r"(byte_val), [cnt] "+r"(bit_cnt)
        : [bsrr] "r"(bsrr), [hi] "r"(set_mask), [lo] "r"(clr_mask)
        : "cc", "memory"
    );
}

static void wheel_rgb(uint32_t pos, uint8_t *r, uint8_t *g, uint8_t *b) {
    pos &= 255u;
    if (pos < 85u) {
        *r = (uint8_t)(255u - pos * 3u);
        *g = (uint8_t)(pos * 3u);
        *b = 0u;
    } else if (pos < 170u) {
        pos -= 85u;
        *r = 0u;
        *g = (uint8_t)(255u - pos * 3u);
        *b = (uint8_t)(pos * 3u);
    } else {
        pos -= 170u;
        *r = (uint8_t)(pos * 3u);
        *g = 0u;
        *b = (uint8_t)(255u - pos * 3u);
    }
}

static void render_matrix(uint32_t frame, int mode, int burst) {
    for (uint32_t y = 0; y < MATRIX_H; y++) {
        for (uint32_t x = 0; x < MATRIX_W; x++) {
            uint8_t r, g, b;
            if (burst) {
                uint32_t dx = (x >= 4u) ? (x - 4u) : (3u - x);
                uint32_t dy = (y >= 4u) ? (y - 4u) : (3u - y);
                uint32_t ring = (dx + dy + frame) & 3u;
                r = 255u;
                g = (ring == 0u) ? 245u : (uint8_t)(160u - ring * 40u);
                b = (ring == 0u) ? 210u : 20u;
            } else if (mode) {
                /* Swirling checkerboard / diamond wave */
                uint32_t hue = ((x * 28u) ^ (y * 28u)) + frame * 18u;
                wheel_rgb(hue, &r, &g, &b);
                if (((x + y + frame) & 1u) == 0u) {
                    r >>= 1; g >>= 1; b >>= 1;
                }
            } else {
                /* Diagonal rainbow plasma */
                uint32_t hue = x * 24u + y * 16u + frame * 16u;
                wheel_rgb(hue, &r, &g, &b);
            }
            uint32_t idx = (y * MATRIX_W + x) * 3u;
            /* WS2812B default wire order is GRB */
            grb_buf[idx + 0u] = g;
            grb_buf[idx + 1u] = r;
            grb_buf[idx + 2u] = b;
        }
    }
}

int main(void) {
    RCC_AHB1ENR |= (1u << 1) | (1u << 2) | (1u << 3); /* GPIOB | GPIOC | GPIOD */
    gpio_mode(GPIOB_BASE, 0, 1);  /* LD1 heartbeat */
    gpio_mode(GPIOB_BASE, 7, 1);  /* LD2 mode */
    gpio_mode(GPIOB_BASE, 14, 1); /* LD3 burst */
    gpio_mode(GPIOC_BASE, 13, 0); /* B1 button */
    gpio_mode(GPIOD_BASE, 0, 0);  /* SW1 mode switch */
    gpio_mode(GPIOD_BASE, 2, 1);  /* PD2 -> WS2812 DIN */
    gpio_set(GPIOD_BASE, 2, 0);

    usart1_init();
    usart1_puts("F429 WS2812B 8x8 Matrix ready (PD2 @ 16 MHz exact timing)\r\n");

    delay_cycles(1600u); /* initial >100 us reset low */

    uint32_t frame = 0;
    int last_mode = -1;
    int last_burst = -1;

    for (;;) {
        int mode  = (int)(GPIO_IDR(GPIOD_BASE) & 1u);
        int burst = (int)((GPIO_IDR(GPIOC_BASE) >> 13u) & 1u);

        gpio_set(GPIOB_BASE, 0, (frame & 1u) != 0u);
        gpio_set(GPIOB_BASE, 7, mode);
        gpio_set(GPIOB_BASE, 14, burst);

        render_matrix(frame, mode, burst);
        ws2812_tx_buffer(grb_buf, sizeof(grb_buf));
        delay_cycles(2400u); /* 150 us latch reset (>50 us spec) */

        if (mode != last_mode || burst != last_burst || (frame % 10u) == 0u) {
            usart1_puts("ws2812 frame=");
            usart1_puti((int32_t)frame);
            usart1_puts(burst ? " pattern=burst\r\n" : (mode ? " pattern=diamond\r\n" : " pattern=rainbow\r\n"));
            last_mode = mode;
            last_burst = burst;
        }
        frame++;
        delay_cycles(120000u); /* ~7.5 ms animation cadence */
    }
}

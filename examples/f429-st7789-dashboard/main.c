/* BoardEcho Example: STM32F429ZI ST7789 Color Telemetry Dashboard (Apache-2.0 / MIT).
 * Drives a 96x64 ST7789 SPI TFT display over SPI1 (PB3/PB5/PB4/PD3/PD4/PD5) with
 * live animated telemetry bars, switch-selectable palette (SW1 on PD0), button
 * boost (B1 on PC13), onboard LEDs (LD1/LD2/LD3), and USART1 telemetry.
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include "../common/stm32f429.h"

#define LCD_W 96u
#define LCD_H 64u

static uint16_t color_wheel(uint32_t pos) {
    pos &= 255u;
    if (pos < 85u) return rgb565((uint8_t)(255u - pos * 3u), (uint8_t)(pos * 3u), 0u);
    if (pos < 170u) {
        pos -= 85u;
        return rgb565(0u, (uint8_t)(255u - pos * 3u), (uint8_t)(pos * 3u));
    }
    pos -= 170u;
    return rgb565((uint8_t)(pos * 3u), 0u, (uint8_t)(255u - pos * 3u));
}

static uint32_t tri_wave(uint32_t phase, uint32_t max_v) {
    uint32_t p = phase & 63u;
    uint32_t t = (p < 32u) ? p : (63u - p);
    return (t * max_v) / 31u;
}

static void render_frame(uint32_t frame, int mode, int boost) {
    uint16_t bg     = mode ? rgb565(20, 26, 38) : rgb565(12, 16, 22);
    uint16_t header = boost ? rgb565(220, 120, 32) : (mode ? rgb565(32, 130, 180) : rgb565(34, 96, 118));
    uint16_t frame_c = rgb565(72, 92, 112);

    uint32_t b0 = 10u + tri_wave(frame * 3u, 74u);
    uint32_t b1 = 10u + tri_wave(frame * 5u + 19u, 74u);
    uint32_t b2 = boost ? 84u : (10u + tri_wave(frame * 2u + 41u, 64u));

    st7789_begin_window(0, 0, LCD_W - 1u, LCD_H - 1u);
    for (uint32_t y = 0; y < LCD_H; y++) {
        for (uint32_t x = 0; x < LCD_W; x++) {
            uint16_t px = bg;
            if (y < 10u) {
                /* Top status banner with animated scanner dot */
                px = header;
                uint32_t dot = (frame * 4u) % LCD_W;
                if (x >= dot && x < dot + 6u && y >= 3u && y <= 6u) {
                    px = rgb565(250, 245, 220);
                }
            } else if (y == 10u || y == 42u || x == 0u || x == LCD_W - 1u || y == LCD_H - 1u) {
                px = frame_c;
            } else if (y >= 14u && y <= 20u && x >= 6u && x < 90u) {
                px = (x - 6u < b0) ? rgb565(82, 224, 152) : rgb565(28, 38, 48);
            } else if (y >= 24u && y <= 30u && x >= 6u && x < 90u) {
                px = (x - 6u < b1) ? rgb565(86, 178, 250) : rgb565(28, 38, 48);
            } else if (y >= 34u && y <= 39u && x >= 6u && x < 90u) {
                px = (x - 6u < b2) ? (boost ? rgb565(255, 108, 72) : rgb565(245, 196, 78))
                                   : rgb565(28, 38, 48);
            } else if (y > 43u && y < LCD_H - 1u && x > 1u && x < LCD_W - 1u) {
                /* Bottom animated color spectrum / telemetry scope */
                if (mode) {
                    px = color_wheel((x * 3u + frame * 10u + (y - 43u) * 4u) & 255u);
                } else {
                    uint32_t wave_y = 45u + tri_wave(x / 2u + frame * 3u, 15u);
                    if (y == wave_y || y == wave_y + 1u) px = rgb565(120, 232, 200);
                    else if ((x & 7u) == 0u || (y & 7u) == 0u) px = rgb565(22, 34, 46);
                }
            }
            st7789_push_px(px);
        }
    }
    st7789_end_window();
}

int main(void) {
    RCC_AHB1ENR |= (1u << 1) | (1u << 2) | (1u << 3); /* GPIOB | GPIOC | GPIOD */
    gpio_mode(GPIOB_BASE, 0, 1);  /* LD1 green */
    gpio_mode(GPIOB_BASE, 7, 1);  /* LD2 blue */
    gpio_mode(GPIOB_BASE, 14, 1); /* LD3 red */
    gpio_mode(GPIOC_BASE, 13, 0); /* B1 button */
    gpio_mode(GPIOD_BASE, 0, 0);  /* SW1 mode switch */

    usart1_init();
    usart1_puts("F429 ST7789 Dashboard ready (96x64 SPI1)\r\n");

    st7789_init(LCD_W, LCD_H);

    uint32_t frame = 0;
    int last_mode = -1;
    int last_boost = -1;

    for (;;) {
        int mode  = (int)(GPIO_IDR(GPIOD_BASE) & 1u);
        int boost = (int)((GPIO_IDR(GPIOC_BASE) >> 13u) & 1u);

        gpio_set(GPIOB_BASE, 0, (frame & 1u) != 0u);
        gpio_set(GPIOB_BASE, 7, mode);
        gpio_set(GPIOB_BASE, 14, boost);

        render_frame(frame, mode, boost);

        if (mode != last_mode || boost != last_boost || (frame % 8u) == 0u) {
            usart1_puts("frame=");
            usart1_puti((int32_t)frame);
            usart1_puts(mode ? " palette=rainbow" : " palette=scope");
            usart1_puts(boost ? " B1=HOLD\r\n" : " B1=idle\r\n");
            last_mode = mode;
            last_boost = boost;
        }
        frame++;
    }
}

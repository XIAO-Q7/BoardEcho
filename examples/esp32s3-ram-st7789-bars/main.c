/* BoardEcho Example: ESP32-S3 RAM-ELF Hardware SPI2 -> ST7789 Color Bars (Apache-2.0 / MIT).
 * Drives a 64x48 ST7789 SPI TFT display using the ESP32-S3 GPSPI2 64-byte hardware
 * FIFO (32 pixels per SPI burst) with zero Espressif ROM dependency.
 *
 * Wiring (circuit.json):
 *   - lcd  (st7789, 64x48): gpio.10=CS, gpio.12=SCL, gpio.11=SDA (IOMUX func 4),
 *                           gpio.4=DC, gpio.5=RES, gpio.6=BLK
 *   - btn  (button, active-low, pull-up) -> gpio.0: switches color-bar / plasma mode
 *   - led1 (led, green)                  <- gpio.2: blinks per completed frame
 *   - USB-Serial/JTAG (0x6003_8000)      -> Workbench UART console
 *
 * Toolchain: xtensa-esp32s3-elf-gcc (-mtext-section-literals -fno-pic -nostdlib)
 */
#include "../common/esp32s3_ram.h"

#define LCD_W 64u
#define LCD_H 48u

static void spi2_send_words(int dc, uint32_t bytes, const uint32_t *words, uint32_t nwords) {
    s3_gpio_write(4u, dc);
    SPI2_REG(0x38u) = SPI2_TRANS_DONE; /* clear TRANS_DONE */
    for (uint32_t i = 0; i < nwords; i++) {
        SPI2_REG(0x98u + i * 4u) = words[i];
    }
    SPI2_REG(0x1Cu) = bytes * 8u - 1u; /* MS_DLEN */
    SPI2_REG(0x00u) = (1u << 23);      /* UPDATE */
    SPI2_REG(0x00u) = (1u << 24);      /* USR start */
    while ((SPI2_REG(0x40u) & SPI2_TRANS_DONE) == 0u) {}
}

static void lcd_cmd(uint8_t cmd) {
    uint32_t w = cmd;
    spi2_send_words(0, 1u, &w, 1u);
}

static void lcd_data4(uint8_t b0, uint8_t b1, uint8_t b2, uint8_t b3) {
    uint32_t w = (uint32_t)b0 | ((uint32_t)b1 << 8) | ((uint32_t)b2 << 16) | ((uint32_t)b3 << 24);
    spi2_send_words(1, 4u, &w, 1u);
}

static void lcd_init(void) {
    /* Control pins: GPIO4=DC, GPIO5=RES (high), GPIO6=BLK (high) */
    s3_gpio_output(4u);
    s3_gpio_output(5u);
    s3_gpio_output(6u);
    s3_gpio_write(5u, 1);
    s3_gpio_write(6u, 1);

    /* GPSPI2 IOMUX function 4: GPIO10=CS0, GPIO11=MOSI/SDA, GPIO12=SCLK/SCL */
    IO_MUX_PIN(10u) = IO_MUX_MCU_SEL(4u);
    IO_MUX_PIN(11u) = IO_MUX_MCU_SEL(4u);
    IO_MUX_PIN(12u) = IO_MUX_MCU_SEL(4u);

    SPI2_REG(0xE8u) = 2u;                        /* XTAL 40 MHz */
    SPI2_REG(0x30u) = 0u;                        /* Master mode */
    SPI2_REG(0x0Cu) = (3u << 12) | (1u << 6) | 3u; /* 10 MHz SCLK */
    SPI2_REG(0x10u) = (1u << 27) | 192u;         /* USR_MOSI | CS_HOLD */
    SPI2_REG(0x14u) = (3u << 22);                /* 3 clocks CS hold */
    SPI2_REG(0x34u) = SPI2_TRANS_DONE;           /* enable TRANS_DONE */

    /* Wait >= 5 ms after RESX release before SLPOUT */
    SYS_REG(0x60u) = 31u;
    s3_delay_cycles(6500u);
    SYS_REG(0x60u) = 0x400u;

    lcd_cmd(0x11u); /* SLPOUT */
    /* Wait >= 5 ms at divided XTAL/32 (1.25 MHz -> 6500 cycles = 5.2 ms) */
    SYS_REG(0x60u) = 31u;
    s3_delay_cycles(6500u);
    SYS_REG(0x60u) = 0x400u;

    lcd_cmd(0x29u); /* DISPON */
    lcd_cmd(0x3Au); /* COLMOD */
    uint32_t colmod = 0x55u;
    spi2_send_words(1, 1u, &colmod, 1u);
}

static uint16_t smpte_bar(uint32_t idx) {
    static const uint16_t bars[8] = {
        0xFFFFu, /* white */
        0xFFE0u, /* yellow */
        0x07FFu, /* cyan */
        0x07E0u, /* green */
        0xF81Fu, /* magenta */
        0xF800u, /* red */
        0x001Fu, /* blue */
        0x2104u, /* slate */
    };
    return bars[idx & 7u];
}

static void render_frame(uint32_t frame, int alt) {
    lcd_cmd(0x2Au);
    lcd_data4(0, 0, 0, (uint8_t)(LCD_W - 1u));
    lcd_cmd(0x2Bu);
    lcd_data4(0, 0, 0, (uint8_t)(LCD_H - 1u));
    lcd_cmd(0x2Cu); /* RAMWR */

    /* Push 64-byte (32-pixel) bursts directly into GPSPI2 W0..W15 FIFO */
    for (uint32_t y = 0; y < LCD_H; y++) {
        for (uint32_t half = 0; half < 2u; half++) {
            uint32_t x0 = half * 32u;
            s3_gpio_write(4u, 1); /* DC=1 pixel data */
            SPI2_REG(0x38u) = SPI2_TRANS_DONE;
            for (uint32_t w = 0; w < 16u; w++) {
                uint32_t xa = x0 + w * 2u;
                uint32_t xb = xa + 1u;
                uint16_t pa, pb;
                if (y < 7u) {
                    uint32_t dot = (frame * 4u) % LCD_W;
                    pa = (xa >= dot && xa < dot + 6u) ? 0xFFFFu : (alt ? 0xD260u : 0x1A52u);
                    pb = (xb >= dot && xb < dot + 6u) ? 0xFFFFu : (alt ? 0xD260u : 0x1A52u);
                } else if (alt) {
                    /* Moving checkerboard / diagonal gradient */
                    pa = s3_rgb565((uint8_t)((xa * 4u + frame * 16u) & 255u),
                                   (uint8_t)((y * 5u + frame * 10u) & 255u),
                                   (uint8_t)((255u - xa * 3u) & 255u));
                    pb = s3_rgb565((uint8_t)((xb * 4u + frame * 16u) & 255u),
                                   (uint8_t)((y * 5u + frame * 10u) & 255u),
                                   (uint8_t)((255u - xb * 3u) & 255u));
                } else {
                    /* Scrolling SMPTE color bars + bottom gray ramp */
                    if (y >= 38u) {
                        uint8_t g1 = (uint8_t)(((xa + frame * 4u) & 63u) * 4u);
                        uint8_t g2 = (uint8_t)(((xb + frame * 4u) & 63u) * 4u);
                        pa = s3_rgb565(g1, g1, g1);
                        pb = s3_rgb565(g2, g2, g2);
                    } else {
                        pa = smpte_bar((xa / 8u + frame) & 7u);
                        pb = smpte_bar((xb / 8u + frame) & 7u);
                    }
                }
                /* Big-endian RGB565 bytes packed little-endian into 32-bit SPI FIFO word */
                SPI2_REG(0x98u + w * 4u) = ((uint32_t)(pa >> 8))
                                         | ((uint32_t)(pa & 0xFFu) << 8)
                                         | ((uint32_t)(pb >> 8) << 16)
                                         | ((uint32_t)(pb & 0xFFu) << 24);
            }
            SPI2_REG(0x1Cu) = 64u * 8u - 1u; /* MS_DLEN = 511 bits */
            SPI2_REG(0x00u) = (1u << 23);    /* UPDATE */
            SPI2_REG(0x00u) = (1u << 24);    /* USR start */
            while ((SPI2_REG(0x40u) & SPI2_TRANS_DONE) == 0u) {}
        }
    }
}

int main(void) {
    s3_gpio_input(0u, 1, 0); /* GPIO0: active-low button */
    s3_gpio_output(2u);      /* GPIO2: heartbeat LED */

    s3_usb_puts("ESP32-S3 RAM-ELF SPI2 -> ST7789 (64x48) ready\r\n");
    lcd_init();

    uint32_t frame = 0;
    for (;;) {
        int alt = (s3_gpio_read(0u) == 0);
        s3_gpio_write(2u, (int)(frame & 1u));
        render_frame(frame, alt);
        if ((frame % 4u) == 0u || alt) {
            s3_usb_puts("[S3-LCD] frame=");
            s3_usb_puti((int32_t)frame);
            s3_usb_puts(alt ? " mode=gradient\r\n" : " mode=bars\r\n");
        }
        frame++;
    }
}

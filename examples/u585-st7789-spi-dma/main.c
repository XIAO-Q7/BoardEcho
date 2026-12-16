/* BoardEcho Example: STM32U585CI SPI1 v2 + GPDMA1 Ch0 ST7789 Scanline Streamer.
 * Demonstrates real Cortex-M33 hardware SPI1 v2 + GPDMA1 Ch0 peripheral-paced
 * DMA transfers streaming 96x64 RGB565 frames to an ST7789 TFT display.
 *
 * Wiring (circuit.json):
 *   - lcd (st7789, 96x64): PA4=CS, PA5=SCL (AF5), PA7=SDA (AF5),
 *                          PB0=DC, PB1=RES, PB2=BLK
 *   - key (PA0 active-low): toggles gradient vs. DMA stripe palette
 *   - led (PC13 active-low): blinks once per completed DMA frame
 *   - USART1: prints DMA frame counter & transfer bytes
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m33 -mthumb)
 */
#include "../common/stm32u585.h"

#define LCD_W 96u
#define LCD_H 64u
#define LINE_BYTES (LCD_W * 2u)

static uint8_t dma_line[LINE_BYTES];

static void spi1_send_blocking(const uint8_t *buf, uint32_t len) {
    SPI1_CR1 = (1u << 12);                /* SPE=0, SSI=1 */
    SPI1_CR2 = len;
    SPI1_CFG1 = 7u | (1u << 28);          /* 8-bit, MBR=/4 */
    SPI1_CFG2 = (1u << 22) | (1u << 26);  /* MASTER | SSM */
    SPI1_IER = 0u;
    SPI1_IFCR = 0x0FF8u;
    SPI1_CR1 = (1u << 0) | (1u << 12);
    SPI1_CR1 = (1u << 0) | (1u << 9) | (1u << 12); /* CSTART */
    for (uint32_t i = 0; i < len; i++) {
        while ((SPI1_SR & (1u << 1)) == 0u) {} /* TXP */
        SPI1_TXDR8 = buf[i];
    }
    while ((SPI1_SR & (1u << 3)) == 0u) {}     /* EOT */
    SPI1_IFCR = (1u << 3) | (1u << 4);
    SPI1_CR1 = (1u << 12);
}

static void spi1_send_dma(const uint8_t *buf, uint32_t len) {
    SPI1_CR1 = (1u << 12);
    SPI1_CR2 = len;
    SPI1_CFG1 = 7u | (1u << 28) | (1u << 15); /* 8-bit, MBR=/4, TXDMAEN */
    SPI1_CFG2 = (1u << 22) | (1u << 26);
    SPI1_IER = 0u;
    SPI1_IFCR = 0x0FF8u;

    DMA_CH(0, DMA_CR)  = (1u << 1);            /* RESET */
    DMA_CH(0, DMA_FCR) = 0x7F00u;
    DMA_CH(0, DMA_TR1) = (1u << 3);            /* 8-bit, SINC=1, DINC=0 */
    DMA_CH(0, DMA_TR2) = 7u | (1u << 10);      /* REQSEL=7 (SPI1_TX), DREQ=1 */
    DMA_CH(0, DMA_BR1) = len;
    DMA_CH(0, DMA_SAR) = (uint32_t)(uintptr_t)buf;
    DMA_CH(0, DMA_DAR) = SPI1_BASE + 0x20u;    /* SPI1_TXDR8 */
    DMA_CH(0, DMA_LLR) = 0u;

    SPI1_CR1 = (1u << 0) | (1u << 12);
    DMA_CH(0, DMA_CR) = (1u << 0);             /* EN */
    SPI1_CR1 = (1u << 0) | (1u << 9) | (1u << 12); /* CSTART */

    while ((DMA_CH(0, DMA_SR) & (1u << 8)) == 0u) {} /* TCF */
    DMA_CH(0, DMA_FCR) = (1u << 8) | (1u << 9);
    while ((SPI1_SR & (1u << 3)) == 0u) {}           /* EOT */
    SPI1_IFCR = (1u << 3) | (1u << 4);
    SPI1_CR1 = (1u << 12);
}

static void lcd_cmd(uint8_t cmd, const uint8_t *args, uint32_t n) {
    u5_gpio_set(GPIOA_BASE, 4, 0); /* CS low */
    u5_gpio_set(GPIOB_BASE, 0, 0); /* DC=0 */
    spi1_send_blocking(&cmd, 1u);
    if (n > 0u) {
        u5_gpio_set(GPIOB_BASE, 0, 1); /* DC=1 */
        spi1_send_blocking(args, n);
    }
    u5_gpio_set(GPIOA_BASE, 4, 1); /* CS high */
}

static void lcd_init(void) {
    RCC_AHB1ENR  |= (1u << 0);  /* GPDMA1 */
    RCC_AHB2ENR1 |= (1u << 0) | (1u << 1) | (1u << 2); /* GPIOA | GPIOB | GPIOC */
    RCC_APB2ENR  |= (1u << 12); /* SPI1 */

    u5_gpio_mode(GPIOA_BASE, 4, 1); u5_gpio_set(GPIOA_BASE, 4, 1); /* PA4 CS */
    u5_gpio_mode(GPIOA_BASE, 5, 2); u5_gpio_af(GPIOA_BASE, 5, 5);  /* PA5 SPI1_SCK */
    u5_gpio_mode(GPIOA_BASE, 7, 2); u5_gpio_af(GPIOA_BASE, 7, 5);  /* PA7 SPI1_MOSI */
    u5_gpio_mode(GPIOB_BASE, 0, 1); u5_gpio_set(GPIOB_BASE, 0, 1); /* PB0 DC */
    u5_gpio_mode(GPIOB_BASE, 1, 1); u5_gpio_set(GPIOB_BASE, 1, 1); /* PB1 RES */
    u5_gpio_mode(GPIOB_BASE, 2, 1); u5_gpio_set(GPIOB_BASE, 2, 1); /* PB2 BLK */

    u5_delay_cycles(25000u);       /* >= 5 ms after RESX release at 4 MHz MSIS */
    lcd_cmd(0x11u, 0, 0);          /* SLPOUT */
    u5_delay_cycles(25000u);       /* >= 5 ms at 4 MHz MSIS */
    uint8_t colmod = 0x55u;        /* RGB565 */
    lcd_cmd(0x3Au, &colmod, 1u);
    lcd_cmd(0x29u, 0, 0);          /* DISPON */
}

static uint16_t palette(uint32_t pos) {
    pos &= 255u;
    if (pos < 85u) return u5_rgb565((uint8_t)(255u - pos * 3u), (uint8_t)(pos * 3u), 40u);
    if (pos < 170u) {
        pos -= 85u;
        return u5_rgb565(30u, (uint8_t)(255u - pos * 3u), (uint8_t)(pos * 3u));
    }
    pos -= 170u;
    return u5_rgb565((uint8_t)(pos * 3u), 40u, (uint8_t)(255u - pos * 3u));
}

static void render_dma_frame(uint32_t frame, int alt) {
    uint8_t caset[4] = {0, 0, 0, (uint8_t)(LCD_W - 1u)};
    uint8_t raset[4] = {0, 0, 0, (uint8_t)(LCD_H - 1u)};
    lcd_cmd(0x2Au, caset, 4u);
    lcd_cmd(0x2Bu, raset, 4u);

    const uint8_t ramwr = 0x2Cu;
    u5_gpio_set(GPIOA_BASE, 4, 0); /* CS low */
    u5_gpio_set(GPIOB_BASE, 0, 0); /* DC=0 */
    spi1_send_blocking(&ramwr, 1u);
    u5_gpio_set(GPIOB_BASE, 0, 1); /* DC=1 */

    /* Stream 64 scanlines via GPDMA1 Ch0 -> SPI1_TXDR8 */
    for (uint32_t y = 0; y < LCD_H; y++) {
        for (uint32_t x = 0; x < LCD_W; x++) {
            uint16_t px;
            if (y < 9u) {
                px = alt ? u5_rgb565(220, 118, 44) : u5_rgb565(36, 134, 178);
                uint32_t bar = (frame * 6u) % LCD_W;
                if (x >= bar && x < bar + 8u && y >= 2u && y <= 6u) px = u5_rgb565(255, 250, 224);
            } else if (alt) {
                /* High-contrast DMA checkerboard + sweeping band */
                uint32_t tile = (((x + frame * 3u) >> 3) ^ ((y + frame * 2u) >> 3)) & 1u;
                px = tile ? palette((x * 2u + y * 3u + frame * 12u) & 255u) : u5_rgb565(18, 24, 34);
            } else {
                /* Smooth diagonal plasma gradient */
                px = palette((x * 2u + y * 3u + frame * 14u) & 255u);
                if (x == 0u || x == LCD_W - 1u || y == LCD_H - 1u) px = u5_rgb565(200, 224, 242);
            }
            dma_line[2u * x]     = (uint8_t)(px >> 8);
            dma_line[2u * x + 1u] = (uint8_t)(px & 0xFFu);
        }
        spi1_send_dma(dma_line, LINE_BYTES);
    }
    u5_gpio_set(GPIOA_BASE, 4, 1); /* CS high */
}

int main(void) {
    lcd_init();
    u5_gpio_mode(GPIOA_BASE, 0, 0);
    u5_gpio_pupd(GPIOA_BASE, 0, 1); /* PA0 KEY pull-up (active-low) */
    u5_gpio_mode(GPIOC_BASE, 13, 1);

    u5_usart1_init();
    u5_usart1_puts("U585 SPI1 v2 + GPDMA1 Ch0 ST7789 Streamer ready (96x64)\r\n");

    uint32_t frame = 0;
    for (;;) {
        int key_pressed = ((GPIO_IDR(GPIOA_BASE) & 1u) == 0u);
        /* LED on PC13 is active-low */
        u5_gpio_set(GPIOC_BASE, 13, (frame & 1u) == 0u);

        render_dma_frame(frame, key_pressed);

        if ((frame % 4u) == 0u || key_pressed) {
            u5_usart1_puts("u5-dma frame=");
            u5_usart1_puti((int32_t)frame);
            u5_usart1_puts(" bytes=");
            u5_usart1_puti((int32_t)(LCD_W * LCD_H * 2u));
            u5_usart1_puts(key_pressed ? " mode=checker\r\n" : " mode=plasma\r\n");
        }
        frame++;
    }
}

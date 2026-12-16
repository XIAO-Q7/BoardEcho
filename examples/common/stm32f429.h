/* Minimal freestanding STM32F429ZI register & peripheral helpers (Apache-2.0 / MIT).
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#ifndef TB_STM32F429_H
#define TB_STM32F429_H

#include <stdint.h>

#define REG32(addr) (*(volatile uint32_t *)(addr))
#define REG8(addr)  (*(volatile uint8_t *)(addr))

/* RCC */
#define RCC_BASE      0x40023800u
#define RCC_AHB1ENR   REG32(RCC_BASE + 0x30u)
#define RCC_APB1ENR   REG32(RCC_BASE + 0x40u)
#define RCC_APB2ENR   REG32(RCC_BASE + 0x44u)

/* GPIO */
#define GPIOA_BASE    0x40020000u
#define GPIOB_BASE    0x40020400u
#define GPIOC_BASE    0x40020800u
#define GPIOD_BASE    0x40020C00u
#define GPIO_MODER(b)   REG32((b) + 0x00u)
#define GPIO_OTYPER(b)  REG32((b) + 0x04u)
#define GPIO_OSPEEDR(b) REG32((b) + 0x08u)
#define GPIO_PUPDR(b)   REG32((b) + 0x0Cu)
#define GPIO_IDR(b)     REG32((b) + 0x10u)
#define GPIO_ODR(b)     REG32((b) + 0x14u)
#define GPIO_BSRR(b)    REG32((b) + 0x18u)
#define GPIO_AFRL(b)    REG32((b) + 0x20u)
#define GPIO_AFRH(b)    REG32((b) + 0x24u)

static inline void gpio_mode(uint32_t base, uint32_t pin, uint32_t mode) {
    uint32_t v = GPIO_MODER(base);
    v = (v & ~(3u << (2u * pin))) | ((mode & 3u) << (2u * pin));
    GPIO_MODER(base) = v;
}

static inline void gpio_pupd(uint32_t base, uint32_t pin, uint32_t pupd) {
    uint32_t v = GPIO_PUPDR(base);
    v = (v & ~(3u << (2u * pin))) | ((pupd & 3u) << (2u * pin));
    GPIO_PUPDR(base) = v;
}

static inline void gpio_af(uint32_t base, uint32_t pin, uint32_t af) {
    if (pin < 8u) {
        uint32_t v = GPIO_AFRL(base);
        v = (v & ~(0xFu << (4u * pin))) | ((af & 0xFu) << (4u * pin));
        GPIO_AFRL(base) = v;
    } else {
        uint32_t s = 4u * (pin - 8u);
        uint32_t v = GPIO_AFRH(base);
        v = (v & ~(0xFu << s)) | ((af & 0xFu) << s);
        GPIO_AFRH(base) = v;
    }
}

static inline void gpio_set(uint32_t base, uint32_t pin, int high) {
    GPIO_BSRR(base) = high ? (1u << pin) : (1u << (pin + 16u));
}

/* USART1 (APB2) */
#define USART1_BASE   0x40011000u
#define USART1_SR     REG32(USART1_BASE + 0x00u)
#define USART1_DR     REG32(USART1_BASE + 0x04u)
#define USART1_BRR    REG32(USART1_BASE + 0x08u)
#define USART1_CR1    REG32(USART1_BASE + 0x0Cu)

static inline void usart1_init(void) {
    RCC_APB2ENR |= (1u << 4);
    USART1_BRR = 16u; /* Fast deterministic 1 Mbaud at 16 MHz HCLK */
    USART1_CR1 = (1u << 13) | (1u << 3) | (1u << 2); /* UE | TE | RE */
}

static inline void usart1_putc(char c) {
    while ((USART1_SR & (1u << 7)) == 0u) {}
    USART1_DR = (uint8_t)c;
}

static inline void usart1_puts(const char *s) {
    while (*s) usart1_putc(*s++);
}

static inline void usart1_puti(int32_t v) {
    char buf[16];
    int n = 0;
    uint32_t u;
    if (v < 0) {
        usart1_putc('-');
        u = (uint32_t)(-(v + 1)) + 1u;
    } else {
        u = (uint32_t)v;
    }
    do {
        buf[n++] = (char)('0' + (u % 10u));
        u /= 10u;
    } while (u > 0u);
    while (n > 0) usart1_putc(buf[--n]);
}

static inline int usart1_try_getc(char *out) {
    if ((USART1_SR & (1u << 5)) == 0u) return 0;
    *out = (char)(USART1_DR & 0xFFu);
    return 1;
}

/* SPI1 (APB2) */
#define SPI1_BASE     0x40013000u
#define SPI1_CR1      REG32(SPI1_BASE + 0x00u)
#define SPI1_SR       REG32(SPI1_BASE + 0x08u)
#define SPI1_DR       REG32(SPI1_BASE + 0x0Cu)

/* I2C1 (APB1) */
#define I2C1_BASE     0x40005400u
#define I2C1_CR1      REG32(I2C1_BASE + 0x00u)
#define I2C1_CR2      REG32(I2C1_BASE + 0x04u)
#define I2C1_DR       REG32(I2C1_BASE + 0x10u)
#define I2C1_SR1      REG32(I2C1_BASE + 0x14u)
#define I2C1_SR2      REG32(I2C1_BASE + 0x18u)
#define I2C1_CCR      REG32(I2C1_BASE + 0x1Cu)
#define I2C1_TRISE    REG32(I2C1_BASE + 0x20u)

/* Approximate delay in HCLK cycles (~3 instructions per loop iteration). */
static inline void delay_cycles(uint32_t cycles) {
    uint32_t iters = cycles / 3u;
    while (iters--) __asm__ volatile("nop");
}

static inline uint16_t rgb565(uint8_t r, uint8_t g, uint8_t b) {
    return (uint16_t)(((r & 0xF8u) << 8) | ((g & 0xFCu) << 3) | (b >> 3));
}

/* ST7789 over SPI1: PB3=SCL (AF5), PB5=SDA/MOSI (AF5), PB4=CS, PD3=DC, PD4=RES, PD5=BLK */
static inline void f429_st7789_bus_init(void) {
    RCC_AHB1ENR |= (1u << 1) | (1u << 3); /* GPIOB | GPIOD */
    RCC_APB2ENR |= (1u << 12);            /* SPI1 */
    gpio_mode(GPIOB_BASE, 3, 2); gpio_af(GPIOB_BASE, 3, 5); /* PB3 SPI1_SCK */
    gpio_mode(GPIOB_BASE, 5, 2); gpio_af(GPIOB_BASE, 5, 5); /* PB5 SPI1_MOSI */
    gpio_mode(GPIOB_BASE, 4, 1); gpio_set(GPIOB_BASE, 4, 1); /* CS high */
    gpio_mode(GPIOD_BASE, 3, 1); gpio_set(GPIOD_BASE, 3, 1); /* DC */
    gpio_mode(GPIOD_BASE, 4, 1); gpio_set(GPIOD_BASE, 4, 1); /* RES high */
    gpio_mode(GPIOD_BASE, 5, 1); gpio_set(GPIOD_BASE, 5, 1); /* BLK on */
    /* Master, BR=fPCLK/2 (8 MHz <= 15.1 MHz limit), SSM | SSI | SPE */
    SPI1_CR1 = (1u << 9) | (1u << 8) | (1u << 6) | (1u << 2);
}

static inline void spi1_tx(uint8_t b) {
    while ((SPI1_SR & (1u << 1)) == 0u) {}
    SPI1_DR = b;
}

static inline void spi1_wait_idle(void) {
    while ((SPI1_SR & (1u << 1)) == 0u) {}
    while ((SPI1_SR & (1u << 7)) != 0u) {}
}

static inline void st7789_cmd(uint8_t cmd, const uint8_t *args, uint32_t n) {
    gpio_set(GPIOB_BASE, 4, 0); /* CS low */
    gpio_set(GPIOD_BASE, 3, 0); /* DC=0 command */
    spi1_tx(cmd);
    spi1_wait_idle();
    if (n > 0u) {
        gpio_set(GPIOD_BASE, 3, 1); /* DC=1 data */
        for (uint32_t i = 0; i < n; i++) spi1_tx(args[i]);
        spi1_wait_idle();
    }
    gpio_set(GPIOB_BASE, 4, 1); /* CS high */
}

static inline void st7789_init(uint16_t w, uint16_t h) {
    f429_st7789_bus_init();
    delay_cycles(96000u);    /* >= 5 ms after RESX release at 16 MHz */
    st7789_cmd(0x11u, 0, 0); /* SLPOUT */
    delay_cycles(96000u);    /* >= 5 ms after SLPOUT at 16 MHz */
    uint8_t colmod = 0x55u;  /* RGB565 */
    st7789_cmd(0x3Au, &colmod, 1u);
    st7789_cmd(0x29u, 0, 0); /* DISPON */
    uint8_t caset[4] = {0, 0, (uint8_t)((w - 1u) >> 8), (uint8_t)((w - 1u) & 0xFFu)};
    uint8_t raset[4] = {0, 0, (uint8_t)((h - 1u) >> 8), (uint8_t)((h - 1u) & 0xFFu)};
    st7789_cmd(0x2Au, caset, 4u);
    st7789_cmd(0x2Bu, raset, 4u);
}

static inline void st7789_begin_window(uint16_t x0, uint16_t y0, uint16_t x1, uint16_t y1) {
    uint8_t caset[4] = {(uint8_t)(x0 >> 8), (uint8_t)x0, (uint8_t)(x1 >> 8), (uint8_t)x1};
    uint8_t raset[4] = {(uint8_t)(y0 >> 8), (uint8_t)y0, (uint8_t)(y1 >> 8), (uint8_t)y1};
    st7789_cmd(0x2Au, caset, 4u);
    st7789_cmd(0x2Bu, raset, 4u);
    gpio_set(GPIOB_BASE, 4, 0); /* CS low */
    gpio_set(GPIOD_BASE, 3, 0); /* DC=0 */
    spi1_tx(0x2Cu);             /* RAMWR */
    spi1_wait_idle();
    gpio_set(GPIOD_BASE, 3, 1); /* DC=1 pixels follow */
}

static inline void st7789_push_px(uint16_t rgb) {
    spi1_tx((uint8_t)(rgb >> 8));
    spi1_tx((uint8_t)(rgb & 0xFFu));
}

static inline void st7789_end_window(void) {
    spi1_wait_idle();
    gpio_set(GPIOB_BASE, 4, 1); /* CS high */
}

#endif

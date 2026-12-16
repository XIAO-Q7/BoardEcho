/* Minimal freestanding STM32U585CI register & peripheral helpers (Apache-2.0 / MIT).
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m33 -mthumb)
 */
#ifndef TB_STM32U585_H
#define TB_STM32U585_H

#include <stdint.h>

#define REG32(addr) (*(volatile uint32_t *)(addr))
#define REG8(addr)  (*(volatile uint8_t *)(addr))

/* RCC (STM32U585) */
#define RCC_BASE      0x46020C00u
#define RCC_AHB1ENR   REG32(RCC_BASE + 0x88u)
#define RCC_AHB2ENR1  REG32(RCC_BASE + 0x8Cu)
#define RCC_APB2ENR   REG32(RCC_BASE + 0xA4u)

/* GPIO (STM32U585 AHB2) */
#define GPIOA_BASE    0x42020000u
#define GPIOB_BASE    0x42020400u
#define GPIOC_BASE    0x42020800u
#define GPIO_MODER(b) REG32((b) + 0x00u)
#define GPIO_PUPDR(b) REG32((b) + 0x0Cu)
#define GPIO_IDR(b)   REG32((b) + 0x10u)
#define GPIO_ODR(b)   REG32((b) + 0x14u)
#define GPIO_BSRR(b)  REG32((b) + 0x18u)
#define GPIO_AFRL(b)  REG32((b) + 0x20u)
#define GPIO_AFRH(b)  REG32((b) + 0x24u)

static inline void u5_gpio_mode(uint32_t base, uint32_t pin, uint32_t mode) {
    uint32_t v = GPIO_MODER(base);
    v = (v & ~(3u << (2u * pin))) | ((mode & 3u) << (2u * pin));
    GPIO_MODER(base) = v;
}

static inline void u5_gpio_pupd(uint32_t base, uint32_t pin, uint32_t pupd) {
    uint32_t v = GPIO_PUPDR(base);
    v = (v & ~(3u << (2u * pin))) | ((pupd & 3u) << (2u * pin));
    GPIO_PUPDR(base) = v;
}

static inline void u5_gpio_af(uint32_t base, uint32_t pin, uint32_t af) {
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

static inline void u5_gpio_set(uint32_t base, uint32_t pin, int high) {
    GPIO_BSRR(base) = high ? (1u << pin) : (1u << (pin + 16u));
}

/* USART1 (STM32U585 APB2) */
#define USART1_BASE   0x40013800u
#define USART1_CR1    REG32(USART1_BASE + 0x00u)
#define USART1_BRR    REG32(USART1_BASE + 0x0Cu)
#define USART1_ISR    REG32(USART1_BASE + 0x1Cu)
#define USART1_RDR    REG32(USART1_BASE + 0x24u)
#define USART1_TDR    REG32(USART1_BASE + 0x28u)

static inline void u5_usart1_init(void) {
    RCC_APB2ENR |= (1u << 14);
    USART1_BRR = 16u;
    USART1_CR1 = (1u << 0) | (1u << 2) | (1u << 3); /* UE | RE | TE */
}

static inline void u5_usart1_putc(char c) {
    while ((USART1_ISR & (1u << 7)) == 0u) {}
    USART1_TDR = (uint8_t)c;
}

static inline void u5_usart1_puts(const char *s) {
    while (*s) u5_usart1_putc(*s++);
}

static inline void u5_usart1_puti(int32_t v) {
    char buf[16];
    int n = 0;
    uint32_t u;
    if (v < 0) {
        u5_usart1_putc('-');
        u = (uint32_t)(-(v + 1)) + 1u;
    } else {
        u = (uint32_t)v;
    }
    do {
        buf[n++] = (char)('0' + (u % 10u));
        u /= 10u;
    } while (u > 0u);
    while (n > 0) u5_usart1_putc(buf[--n]);
}

/* SPI1 v2 (STM32U585 APB2) */
#define SPI1_BASE     0x40013000u
#define SPI1_CR1      REG32(SPI1_BASE + 0x00u)
#define SPI1_CR2      REG32(SPI1_BASE + 0x04u)
#define SPI1_CFG1     REG32(SPI1_BASE + 0x08u)
#define SPI1_CFG2     REG32(SPI1_BASE + 0x0Cu)
#define SPI1_IER      REG32(SPI1_BASE + 0x10u)
#define SPI1_SR       REG32(SPI1_BASE + 0x14u)
#define SPI1_IFCR     REG32(SPI1_BASE + 0x18u)
#define SPI1_TXDR8    REG8(SPI1_BASE + 0x20u)

/* GPDMA1 (STM32U585 AHB1) */
#define GPDMA_BASE    0x40020000u
#define DMA_CH(n, o)  REG32(GPDMA_BASE + 0x50u + (n) * 0x80u + (o))
#define DMA_FCR       0x0Cu
#define DMA_SR        0x10u
#define DMA_CR        0x14u
#define DMA_TR1       0x40u
#define DMA_TR2       0x44u
#define DMA_BR1       0x48u
#define DMA_SAR       0x4Cu
#define DMA_DAR       0x50u
#define DMA_LLR       0x7Cu

static inline void u5_delay_cycles(uint32_t cycles) {
    uint32_t iters = cycles / 3u;
    while (iters--) __asm__ volatile("nop");
}

static inline uint16_t u5_rgb565(uint8_t r, uint8_t g, uint8_t b) {
    return (uint16_t)(((r & 0xF8u) << 8) | ((g & 0xFCu) << 3) | (b >> 3));
}

#endif

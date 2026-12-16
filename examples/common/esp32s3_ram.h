/* Minimal freestanding ESP32-S3 RAM-ELF register helpers (Apache-2.0 / MIT).
 * Runs directly from IRAM/DRAM with zero Espressif ROM dependency.
 * Toolchain: xtensa-esp32s3-elf-gcc (-mtext-section-literals -fno-pic -nostdlib)
 */
#ifndef TB_ESP32S3_RAM_H
#define TB_ESP32S3_RAM_H

#include <stdint.h>

#define REG32(addr) (*(volatile uint32_t *)(addr))

/* GPIO controller */
#define GPIO_BASE        0x60004000u
#define GPIO_OUT         REG32(GPIO_BASE + 0x04u)
#define GPIO_OUT_W1TS    REG32(GPIO_BASE + 0x08u)
#define GPIO_OUT_W1TC    REG32(GPIO_BASE + 0x0Cu)
#define GPIO_ENABLE_W1TS REG32(GPIO_BASE + 0x24u)
#define GPIO_ENABLE_W1TC REG32(GPIO_BASE + 0x28u)
#define GPIO_IN          REG32(GPIO_BASE + 0x3Cu)

/* IO_MUX */
#define IO_MUX_PIN(n)    REG32(0x60009004u + 4u * (uint32_t)(n))
#define IO_MUX_MCU_SEL(f) (((uint32_t)(f) & 7u) << 12)
#define IO_MUX_FUN_IE     (1u << 9)
#define IO_MUX_FUN_WPU    (1u << 8)
#define IO_MUX_FUN_WPD    (1u << 7)

static inline void s3_gpio_output(uint32_t pin) {
    IO_MUX_PIN(pin) = IO_MUX_MCU_SEL(1u);
    GPIO_ENABLE_W1TS = (1u << pin);
}

static inline void s3_gpio_input(uint32_t pin, int pull_up, int pull_down) {
    uint32_t v = IO_MUX_MCU_SEL(1u) | IO_MUX_FUN_IE;
    if (pull_up) v |= IO_MUX_FUN_WPU;
    if (pull_down) v |= IO_MUX_FUN_WPD;
    IO_MUX_PIN(pin) = v;
    GPIO_ENABLE_W1TC = (1u << pin);
}

static inline void s3_gpio_write(uint32_t pin, int high) {
    if (high) GPIO_OUT_W1TS = (1u << pin);
    else GPIO_OUT_W1TC = (1u << pin);
}

static inline int s3_gpio_read(uint32_t pin) {
    return (int)((GPIO_IN >> pin) & 1u);
}

/* SYSTEM clock control */
#define SYS_REG(off)     REG32(0x600C0000u + (off))

/* Xtensa CCOUNT */
static inline uint32_t s3_ccount(void) {
    uint32_t v;
    __asm__ volatile("rsr %0, ccount" : "=a"(v));
    return v;
}

static inline void s3_delay_cycles(uint32_t cycles) {
    uint32_t t0 = s3_ccount();
    while ((uint32_t)(s3_ccount() - t0) < cycles) {}
}

/* USB-Serial/JTAG console (0x6003_8000) */
#define USB_SJ_EP1       REG32(0x60038000u)
#define USB_SJ_EP1_CONF  REG32(0x60038004u)

static inline void s3_usb_flush(void) {
    USB_SJ_EP1_CONF = 1u; /* WR_DONE */
    /* Wait briefly for host IN-token drain if attached; bounded so detached runs never hang. */
    for (uint32_t i = 0; i < 120000u; i++) {
        if ((USB_SJ_EP1_CONF & 2u) != 0u) break;
    }
}

static inline void s3_usb_puts(const char *s) {
    uint32_t chunk = 0;
    while (*s) {
        for (uint32_t i = 0; i < 120000u; i++) {
            if ((USB_SJ_EP1_CONF & 2u) != 0u) break;
        }
        if ((USB_SJ_EP1_CONF & 2u) == 0u) return;
        USB_SJ_EP1 = (uint8_t)(*s++);
        if (++chunk == 64u) {
            s3_usb_flush();
            chunk = 0;
        }
    }
    if (chunk > 0u) s3_usb_flush();
}

static inline void s3_usb_puti(int32_t v) {
    char buf[16];
    int n = 0;
    uint32_t u;
    if (v < 0) {
        buf[0] = '-';
        buf[1] = 0;
        s3_usb_puts(buf);
        u = (uint32_t)(-(v + 1)) + 1u;
    } else {
        u = (uint32_t)v;
    }
    do {
        buf[n++] = (char)('0' + (u % 10u));
        u /= 10u;
    } while (u > 0u);
    char out[16];
    for (int i = 0; i < n; i++) out[i] = buf[n - 1 - i];
    out[n] = 0;
    s3_usb_puts(out);
}

/* GPSPI2 (0x6002_4000) */
#define SPI2_REG(off)    REG32(0x60024000u + (off))
#define SPI2_TRANS_DONE  (1u << 12)

static inline uint16_t s3_rgb565(uint8_t r, uint8_t g, uint8_t b) {
    return (uint16_t)(((r & 0xF8u) << 8) | ((g & 0xFCu) << 3) | (b >> 3));
}

#endif

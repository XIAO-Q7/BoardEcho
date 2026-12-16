/* BoardEcho ESP32-S3 RAM ELF: long-run heartbeat (Apache-2.0 / MIT). */
#include "../common/esp32s3_ram.h"

/* Nominal tick at 160 MHz. The same cycles take four times as long at 40 MHz. */
#define CYCLES_PER_MS 160000u
#define TIMG0(off) REG32(0x6001f000u + (off))
#define RTC_CNTL(off) REG32(0x60008000u + (off))

/* RAM boot skips the ROM. Service all three watchdogs from the main loop,
 * then restore write protection. A stalled loop must still cause a reset. */
static void feed_watchdogs(void) {
    TIMG0(0x64) = 0x50d83aa1u; /* MWDT0 */
    TIMG0(0x60) = 1u;
    TIMG0(0x64) = 0;
    RTC_CNTL(0xb0) = 0x50d83aa1u; /* RWDT */
    RTC_CNTL(0xac) = 1u << 31;
    RTC_CNTL(0xb0) = 0;
    RTC_CNTL(0xb8) = 0x8f1d312au; /* Super watchdog */
    RTC_CNTL(0xb4) |= 1u << 29;
    RTC_CNTL(0xb8) = 0;
}

/* One short packet per second. Never block the heartbeat on a detached host. */
static void report(uint32_t seconds, int pressed) {
    if (!(USB_SJ_EP1_CONF & 2u)) return;
    const char *prefix = "[S3] uptime=";
    while (*prefix) USB_SJ_EP1 = *prefix++;
    char digits[10];
    unsigned n = 0;
    do {
        digits[n++] = '0' + seconds % 10u;
        seconds /= 10u;
    } while (seconds);
    while (n) USB_SJ_EP1 = digits[--n];
    const char *suffix = pressed ? "s BTN=down\r\n" : "s BTN=up\r\n";
    while (*suffix) USB_SJ_EP1 = *suffix++;
    USB_SJ_EP1_CONF = 1u; /* WR_DONE */
}

int main(void) {
    /* RAM entry starts in exception mode, which suppresses Xtensa LOOP
     * back-edges. Enter normal call0 execution, keeping interrupts masked. */
    __asm__ volatile("wsr.ps %0\n\trsync" :: "a"(0x0fu) : "memory");
    s3_gpio_input(0, 1, 0);
    s3_gpio_output(2);
    s3_gpio_output(5);
    feed_watchdogs();
    uint32_t epoch = s3_ccount();
    uint32_t seconds = 0;
    unsigned ms = 0;
    for (;;) {
        /* Unsigned subtraction survives CCOUNT wrap. Keep the original phase
         * instead of adding the execution time of GPIO and USB to each tick. */
        while ((uint32_t)(s3_ccount() - epoch) < CYCLES_PER_MS) {}
        epoch += CYCLES_PER_MS;
        int pressed = !s3_gpio_read(0);
        s3_gpio_write(5, pressed);
        ++ms;
        if (ms % 100u == 0) feed_watchdogs();
        if (ms == 500) s3_gpio_write(2, 1);
        if (ms == 1000) {
            s3_gpio_write(2, 0);
            ms = 0;
            report(++seconds, pressed);
        }
    }
}

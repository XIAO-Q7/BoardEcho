/* NUCLEO-F429ZI, reset HSI=16 MHz. No host calls. GPIO D0/D1 open drain
 * with external pull-ups for software I2C. SPI mode 0 on D0..D3. */
#pragma once
#include <stdint.h>
#define R(x) (*(volatile uint32_t *)(x))
#define G 0x40020c00u
#define PIN(n) ((R(G + 16) >> (n)) & 1u)
static inline void put(unsigned n, unsigned high) { R(G + 24) = 1u << (high ? n : n + 16); }
static inline void wait_half(void) {
  for (volatile int i = 0; i < 4; i++)
    __asm__ volatile("nop");
}
static void delay_us(uint32_t us) {
  while (us) {
    uint32_t n = us > 500000 ? 500000 : us;
    us -= n;
    R(0xe000e010) = 0;
    R(0xe000e014) = n * 16 - 1;
    R(0xe000e018) = 0;
    R(0xe000e010) = 5;
    while (!(R(0xe000e010) & (1u << 16))) {
    }
    R(0xe000e010) = 0;
  }
}
static void delay_ms(uint32_t ms) { delay_us(ms * 1000); }
static void debug(const char *const fmt, ...) { (void)fmt; }
static uint8_t ready(void) { return 0; }
static void tx(char c) {
  while (!(R(0x40011000) & 128)) {
  }
  R(0x40011004) = c;
}
static int test(void);
/* Inspection buffer holds observations made by the application. */
volatile uint32_t results[16] __attribute__((section(".bss.results")));
extern uint32_t _sidata, _sdata, _edata, _sbss, _ebss;
void reset_handler(void) {
  uint32_t *q = &_sidata;
  for (uint32_t *p = &_sdata; p < &_edata;)
    *p++ = *q++;
  for (uint32_t *p = &_sbss; p < &_ebss;)
    *p++ = 0;
  R(0x40023830) |= 9;
  (void)R(0x40023830);
  R(0x40020024) = (R(0x40020024) & ~0xf0u) | 0x70u;
  R(0x40020000) = (R(0x40020000) & ~(3u << 18)) | (2u << 18);
  R(0x40023844) |= 16;
  (void)R(0x40023844);
  R(0x40011008) = 139;
  R(0x4001100c) = 0x2008;
#ifdef USE_SPI
  put(2, 1);
  R(G) = (R(G) & ~255u) | 0x15u;
#else
  put(0, 1);
  put(1, 1);
  put(2, 1);
  R(G + 4) |= 3u;
  R(G) = (R(G) & ~255u) | 0x15u;
#endif
  int ok = test();
  results[15] = ok ? 1 : 2;
  tx(ok ? 'O' : 'N');
  tx(ok ? 'K' : 'O');
  while (!(R(0x40011000) & 64)) {
  }
  for (;;)
    __asm__ volatile("wfi");
}
__attribute__((used, section(".vectors")))
const uintptr_t vectors[] = {0x20020000u, (uintptr_t)reset_handler};
#ifndef USE_SPI
static void start(void) {
  put(1, 1);
  wait_half();
  put(0, 1);
  wait_half();
  put(1, 0);
  wait_half();
  put(0, 0);
}
static void stop(void) {
  put(1, 0);
  wait_half();
  put(0, 1);
  wait_half();
  put(1, 1);
  wait_half();
}
static uint8_t send_byte(uint8_t v) {
  for (int i = 7; i >= 0; i--) {
    put(1, (v >> i) & 1);
    wait_half();
    put(0, 1);
    wait_half();
    put(0, 0);
  }
  put(1, 1);
  wait_half();
  put(0, 1);
  wait_half();
  uint8_t nack = PIN(1);
  put(0, 0);
  return nack;
}
static uint8_t get_byte(uint8_t last) {
  uint8_t v = 0;
  put(1, 1);
  for (int i = 0; i < 8; i++) {
    wait_half();
    put(0, 1);
    wait_half();
    v = (v << 1) | PIN(1);
    put(0, 0);
  }
  put(1, last);
  wait_half();
  put(0, 1);
  wait_half();
  put(0, 0);
  put(1, 1);
  return v;
}
static uint8_t write_i2c(uint8_t addr, uint8_t reg, uint8_t *buf, uint16_t len) {
  start();
  int err = send_byte(addr) || send_byte(reg);
  while (!err && len--)
    err = send_byte(*buf++);
  stop();
  return err;
}
static uint8_t read_i2c(uint8_t addr, uint8_t reg, uint8_t *buf, uint16_t len) {
  start();
  int err = send_byte(addr) || send_byte(reg);
  if (!err) {
    start();
    err = send_byte(addr | 1);
  }
  if (!err)
    for (int i = 0; i < len; i++)
      buf[i] = get_byte(i + 1 == len);
  stop();
  return err;
}
#endif

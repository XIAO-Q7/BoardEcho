/* Port 0 SCL, 1 SDA. Only drive SDA low; release it for high and master ACK. */
#pragma once
#include <stdint.h>
typedef struct {
  uint8_t clk, sda, phase, bits, byte, read, ack, address;
  uint32_t count;
} Twi;
static void idle(Twi *b) {
  b->clk = b->sda = 1;
  b->phase = 0;
}

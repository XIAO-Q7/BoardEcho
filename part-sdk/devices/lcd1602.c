/* I2C backpack, P0 RS P1 RW P2 E P3 light, P4-P7 D4-D7. Write-only subset.
 * Timing, custom glyph shapes and optical effects are outside this test. */
#include "twi.h"
typedef struct {
  Twi bus;
  uint8_t port, four, half, upper, rs, ac, enabled, down, ram[128];
  uint32_t data, cmd, unsupported;
} State;
#include "device.h"
MODEL("lcd1602", "LCD 16x2 (PCF8574, HD44780)");
static const tb_part_v1_port ports[] = {PIN("SCL", 1), PIN("SDA", 3)};
#define ADDRESS 0x27
static int32_t reset(void *v, uint64_t t) {
  (void)t;
  Device *d = v;
  memset(&d->s, 0, sizeof(State));
  idle(&d->s.bus);
  d->s.port = 255;
  memset(d->s.ram, ' ', 128);
  return drive(d, 1, TB_PART_HIZ);
}
static void latch(State *s, unsigned rs, uint8_t b) {
  if (rs) {
    s->ram[s->ac] = b;
    s->ac = (s->ac + (s->down ? 127 : 1)) & 127;
    s->data++;
    return;
  }
  s->cmd++;
  if (b & 128)
    s->ac = b & 127;
  else if (b & 64)
    s->unsupported++;
  else if (b & 32)
    s->four = !(b & 16);
  else if (b & 16)
    s->unsupported++;
  else if (b & 8)
    s->enabled = (b >> 2) & 1;
  else if (b & 4) {
    s->down = !(b & 2);
    s->unsupported += b & 1;
  } else if (b & 2)
    s->ac = 0;
  else if (b & 1) {
    s->ac = 0;
    s->down = 0;
    memset(s->ram, ' ', 128);
  }
}
static int select_device(Device *d, uint64_t t, int rd) {
  (void)d;
  (void)t;
  return !rd;
}
static int receive(Device *d, uint64_t t, uint8_t x) {
  (void)t;
  State *s = &d->s;
  int falling = (s->port & 4) && !(x & 4);
  s->port = x;
  if (!falling)
    return 1;
  if (x & 2) {
    s->unsupported++;
    return 1;
  }
  if (!s->four)
    latch(s, x & 1, x & 240);
  else if (!s->half) {
    s->half = 1;
    s->upper = x & 240;
    s->rs = x & 1;
  } else {
    s->half = 0;
    if (s->rs != (x & 1))
      s->unsupported++;
    else
      latch(s, s->rs, s->upper | (x >> 4));
  }
  return 1;
}
static uint8_t transmit(Device *d, uint64_t t) {
  (void)d;
  (void)t;
  return 255;
}
#include "twi.inc"
static int32_t digital(void *v, uint64_t t, uint32_t p, uint32_t x) { return bus(v, t, p, x); }
static int32_t view(void *v, tb_part_v1_out o) {
  State *s = &((Device *)v)->s;
  *o.used = 0;
  field(o, "writes", s->data);
  field(o, "on", s->enabled);
  field(o, "light", (s->port >> 3) & 1);
  field(o, "unsupported", s->unsupported);
  for (int k = 0; k < 2; k++) {
    text(o, k ? ",\"row2\":\"" : ",\"row1\":\"");
    for (int i = 0; i < 16; i++) {
      unsigned c = s->enabled ? s->ram[64 * k + i] : ' ';
      if (c == 223)
        text(o, "\xc2\xb0");
      else {
        if (c == '"' || c == '\\')
          add(o, '\\');
        add(o, c >= 32 && c < 127 ? c : '?');
      }
    }
    add(o, '"');
  }
  return finish(o);
}
EXPORT_PART(NULL)
#include "tb_part_v1_wasm_shim.h"

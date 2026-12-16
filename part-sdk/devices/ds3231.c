/* DS3231: Vcc-powered, 24-hour calendar, 1 Hz divider and alarm 1. */
#include "twi.h"
typedef struct {
  Twi bus;
  uint8_t regs[19], shadow[7], ptr, first;
  uint32_t ticks, alarms;
  uint64_t deadline;
} State;
#include "device.h"
MODEL("ds3231", "DS3231");
static const tb_part_v1_port ports[] = {PIN("SCL", 1), PIN("SDA", 3), PIN("INT", 2)};
#define ADDRESS 0x68
static unsigned dec(uint8_t x) { return 10 * (x >> 4) + (x & 15); }
static unsigned bcd(unsigned x) { return (x / 10) * 16 + x % 10; }
static int schedule(Device *d, uint64_t t) {
  d->s.deadline = t + 1000000000ull;
  return d->host->arm_timer(d->host->ctx, 1, d->s.deadline);
}
static int irq(Device *d) {
  uint8_t *r = d->s.regs;
  return drive(d, 2, ((r[14] & 5) == 5 && (r[15] & 1)) ? TB_PART_LOW : TB_PART_HIZ);
}
static int32_t reset(void *v, uint64_t t) {
  Device *d = v;
  memset(&d->s, 0, sizeof(State));
  State *s = &d->s;
  idle(&s->bus);
  s->regs[3] = s->regs[4] = s->regs[5] = 1;
  s->regs[14] = 0x1c;
  s->regs[15] = 0x88;
  s->regs[17] = 25;
  if (drive(d, 1, 2) || irq(d))
    return -1;
  return schedule(d, t);
}
static int inc(uint8_t *reg, int limit, int start) {
  int n = dec(*reg) + 1;
  *reg = bcd(n > limit ? start : n);
  return n > limit;
}
static void tick(uint8_t *r) {
  if (!inc(r, 59, 0) || !inc(r + 1, 59, 0) || !inc(r + 2, 23, 0))
    return;
  inc(r + 3, 7, 1);
  const uint8_t days[] = {0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
  int m = dec(r[5] & 31), cent = r[5] & 128;
  unsigned y = 2000 + dec(r[6]) + (cent ? 100 : 0);
  if (m < 1 || m > 12)
    return;
  if (!inc(r + 4, days[m] + (m == 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)), 1))
    return;
  if (++m > 12) {
    m = 1;
    if (inc(r + 6, 99, 0))
      cent ^= 128;
  }
  r[5] = cent | bcd(m);
}
static int32_t timer(void *v, uint64_t now, uint32_t token) {
  Device *d = v;
  State *s = &d->s;
  if (token != 1 || now < s->deadline)
    return 0;
  uint8_t *r = s->regs;
  tick(r);
  s->ticks++;
  int match = 1;
  for (int i = 0; i < 4; i++) {
    unsigned idx = i != 3 ? i : ((r[10] & 64) ? 3 : 4);
    if (!(r[7 + i] & 128) && (r[7 + i] & 63) != r[idx])
      match = 0;
  }
  if (match) {
    r[15] |= 1;
    s->alarms++;
  }
  if (irq(d))
    return -1;
  return schedule(d, s->deadline);
}
static int select_device(Device *d, uint64_t t, int read) {
  (void)t;
  State *s = &d->s;
  s->first = !read;
  memcpy(s->shadow, s->regs, 7);
  return 1;
}
static int receive(Device *d, uint64_t t, uint8_t b) {
  State *s = &d->s;
  if (s->first) {
    s->first = 0;
    if (b >= 19)
      return 0;
    s->ptr = b;
    return 1;
  }
  uint8_t a = s->ptr;
  s->ptr = (a + 1) % 19;
  if (a == 15)
    s->regs[a] = (s->regs[a] & b & 0x83) | (b & 8);
  else if (a < 17) {
    if (a == 2 && (b & 64))
      return 0;
    s->regs[a] = b;
  }
  if (a == 0 && schedule(d, t))
    return 0;
  return !irq(d);
}
static uint8_t transmit(Device *d, uint64_t t) {
  (void)t;
  State *s = &d->s;
  int a = s->ptr;
  s->ptr = (a + 1) % 19;
  if (!s->ptr)
    memcpy(s->shadow, s->regs, 7);
  return a < 7 ? s->shadow[a] : s->regs[a];
}
#include "twi.inc"
static int32_t digital(void *v, uint64_t t, uint32_t p, uint32_t x) { return bus(v, t, p, x); }
static int32_t view(void *v, tb_part_v1_out o) {
  State *s = &((Device *)v)->s;
  uint8_t *r = s->regs;
  *o.used = 0;
  field(o, "month", dec(r[5] & 31));
  field(o, "date", dec(r[4]));
  field(o, "hour", dec(r[2]));
  field(o, "minute", dec(r[1]));
  field(o, "second", dec(r[0]));
  field(o, "alarms", s->alarms);
  field(o, "ticks", s->ticks);
  return finish(o);
}
EXPORT_PART(timer)
#include "tb_part_v1_wasm_shim.h"

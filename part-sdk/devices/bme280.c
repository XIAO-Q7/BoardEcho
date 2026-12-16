/* BME280 0x76. Deterministic calibration and raw physical stimulus; the
 * embedded driver, not this model, performs compensation. */
#include "twi.h"
typedef struct {
  Twi bus;
  uint8_t reg[256], ptr, first, latched_h, shadow[8];
  uint32_t samples, busy_reads, unsupported;
  uint8_t pending_ctrl, pending;
  uint64_t ready;
} State;
#include "device.h"
MODEL("bme280", "BME280");
static const tb_part_v1_port ports[] = {PIN("SCL", 1), PIN("SDA", 3)};
#define ADDRESS 0x76
enum { RESET_DONE = 1, SAMPLE_DONE, STANDBY_DONE };
enum { MODE_MASK = 3, NORMAL = 3, MEASURING = 8, IM_UPDATE = 1 };
static void defaults(State *s) {
  uint8_t *r = s->reg;
  memset(r, 0, 256);
  r[0xd0] = 0x60;
  s->latched_h = 0;
  s->pending = 0;
  const uint16_t cal[] = {27504, 26435, (uint16_t)-1000, 36477, (uint16_t)-10685, 3024,
                          2855,  140,   (uint16_t)-7,    15500, (uint16_t)-14600, 6000};
  for (int i = 0; i < 12; i++) {
    r[0x88 + 2 * i] = cal[i];
    r[0x89 + 2 * i] = cal[i] >> 8;
  }
  r[0xa1] = 75;
  r[0xe1] = 0x6a;
  r[0xe2] = 1;
  r[0xe3] = 0;
  r[0xe4] = 0x14;
  r[0xe5] = 0x2e;
  r[0xe6] = 3;
  r[0xe7] = 30;
  r[0xf7] = r[0xfa] = r[0xfd] = 128;
}
static int32_t reset(void *v, uint64_t t) {
  (void)t;
  Device *d = v;
  memset(&d->s, 0, sizeof(State));
  idle(&d->s.bus);
  defaults(&d->s);
  return drive(d, 1, 2);
}
static unsigned factor(unsigned n) { return !n ? 0 : n >= 5 ? 16 : 1u << (n - 1); }
static int begin_sample(Device *d, uint64_t t) {
  State *s = &d->s;
  uint8_t b = s->reg[0xf4];
  unsigned temp = factor(b >> 5), p = factor(b >> 2 & 7), h = factor(s->latched_h);
  s->ready = t + 1000ull * (1250 + 2300 * (temp + p + h) + 575 * ((p != 0) + (h != 0)));
  s->reg[0xf3] |= MEASURING;
  return d->host->arm_timer(d->host->ctx, SAMPLE_DONE, s->ready);
}
static int apply_ctrl(Device *d, uint64_t t, uint8_t ctrl) {
  State *s = &d->s;
  s->reg[0xf4] = ctrl;
  s->latched_h = s->reg[0xf2];
  return (ctrl & MODE_MASK) ? begin_sample(d, t) : 0;
}
static int32_t timer(void *v, uint64_t t, uint32_t token) {
  Device *d = v;
  State *s = &d->s;
  uint8_t *r = s->reg;
  if (t < s->ready)
    return 0;
  if (token == RESET_DONE) {
    r[0xf3] &= ~IM_UPDATE;
    return 0;
  }
  if (token == STANDBY_DONE && (r[0xf4] & MODE_MASK) == NORMAL && !(r[0xf3] & MEASURING))
    return begin_sample(d, t);
  if (token != SAMPLE_DONE || !(r[0xf3] & MEASURING))
    return 0;
  const unsigned sample[] = {415148, 519888, 30000};
  const unsigned osr[] = {r[0xf4] >> 2 & 7, r[0xf4] >> 5, s->latched_h};
  for (int i = 0; i < 3; i++) {
    uint32_t raw = osr[i] ? sample[i] : (i == 2 ? 0x8000 : 0x80000);
    int j = 0xf7 + 3 * i;
    if (i < 2)
      raw <<= 4;
    else
      raw <<= 8;
    r[j] = raw >> 16;
    r[j + 1] = raw >> 8;
    if (i < 2)
      r[j + 2] = raw;
  }
  r[0xf3] &= ~MEASURING;
  s->samples++;
  if (s->pending) {
    s->pending = 0;
    return apply_ctrl(d, t, s->pending_ctrl);
  }
  if ((r[0xf4] & MODE_MASK) != NORMAL) {
    r[0xf4] &= ~MODE_MASK; /* forced mode returns to sleep */
    return 0;
  }
  /* Bosch table 27: encodings 6 and 7 are 10 and 20 ms, not powers of two. */
  static const uint32_t standby_us[] = {500, 62500, 125000, 250000, 500000, 1000000, 10000, 20000};
  s->ready = t + 1000ull * standby_us[r[0xf5] >> 5];
  return d->host->arm_timer(d->host->ctx, STANDBY_DONE, s->ready);
}
static int select_device(Device *d, uint64_t t, int read) {
  (void)t;
  State *s = &d->s;
  s->first = !read;
  if (read)
    memcpy(s->shadow, s->reg + 0xf7, 8);
  return 1;
}
static int receive(Device *d, uint64_t t, uint8_t b) {
  State *s = &d->s;
  uint8_t *r = s->reg;
  if (s->first) {
    s->ptr = b;
    s->first = 0;
    return 1;
  }
  s->first = 1; /* multi-write consists of register/data pairs */
  switch (s->ptr) {
  case 0xe0:
    if (b == 0xb6) {
      if (r[0xf3] & MEASURING)
        d->host->cancel_timer(d->host->ctx, SAMPLE_DONE);
      else if ((r[0xf4] & MODE_MASK) == NORMAL)
        d->host->cancel_timer(d->host->ctx, STANDBY_DONE);
      defaults(s);
      r[0xf3] = IM_UPDATE;
      s->ready = t + 2000000;
      return !d->host->arm_timer(d->host->ctx, RESET_DONE, s->ready);
    }
    break;
  case 0xf2:
    if (!s->pending)
      r[0xf2] = b & 7;
    break;
  case 0xf5:
    if (!(r[0xf4] & MODE_MASK))
      r[0xf5] = b & 0xfd;
    break;
  case 0xf4:
    if ((r[0xf3] & IM_UPDATE) || s->pending)
      break;
    if (r[0xf3] & MEASURING) {
      /* §3.3.1: finish with the old settings before executing the first request. */
      s->pending_ctrl = b;
      s->pending = 1;
      break;
    }
    if ((r[0xf4] & MODE_MASK) == NORMAL)
      d->host->cancel_timer(d->host->ctx, STANDBY_DONE);
    return !apply_ctrl(d, t, b);
  default:
    break;
  }
  return 1;
}
static uint8_t transmit(Device *d, uint64_t t) {
  (void)t;
  State *s = &d->s;
  uint8_t a = s->ptr++;
  if (a == 0xf3 && (s->reg[a] & MEASURING))
    s->busy_reads++;
  return a >= 0xf7 && a <= 0xfe ? s->shadow[a - 0xf7] : s->reg[a];
}
#include "twi.inc"
static int32_t digital(void *v, uint64_t t, uint32_t p, uint32_t x) { return bus(v, t, p, x); }
static int32_t view(void *v, tb_part_v1_out o) {
  State *s = &((Device *)v)->s;
  *o.used = 0;
  field(o, "samples", s->samples);
  field(o, "busy_reads", s->busy_reads);
  field(o, "measuring", (s->reg[0xf3] >> 3) & 1);
  field(o, "unsupported", s->unsupported);
  return finish(o);
}
EXPORT_PART(timer)
#include "tb_part_v1_wasm_shim.h"

#include "tb_part_v1.h"
#include <stddef.h>

#define SPAN(s) {(const uint8_t *)(s), sizeof(s) - 1}
static const char schema[] =
#include "schema.inc"
    ;
typedef struct {
  const tb_part_v1_host *host;
  uint64_t count, total, windows;
  uint32_t threshold, ms;
  uint8_t edge, in, rst, low, force, alarm;
} Counter;
static Counter pool[256];
static uint8_t occupied[256];

/* Parameters are flat, validated scalar JSON. Match complete quoted keys. */
static int prefix(tb_part_v1_bytes b, const char *s) {
  for (uint32_t i = 0; *s; s++, i++)
    if (i >= b.len || b.ptr[i] != (uint8_t)*s)
      return 0;
  return 1;
}
static tb_part_v1_bytes field(tb_part_v1_bytes b, const char *k) {
  for (uint32_t i = 0; i < b.len; i++)
    if (b.ptr[i] == '"') {
      uint32_t j = i + 1;
      const char *s = k;
      while (*s && j < b.len && *s == b.ptr[j])
        s++, j++;
      if (*s || j >= b.len || b.ptr[j++] != '"')
        continue;
      while (j < b.len && b.ptr[j] <= 32)
        j++;
      if (j >= b.len || b.ptr[j++] != ':')
        continue;
      while (j < b.len && b.ptr[j] <= 32)
        j++;
      return (tb_part_v1_bytes){b.ptr + j, b.len - j};
    }
  return (tb_part_v1_bytes){0, 0};
}
static uint32_t integer(tb_part_v1_bytes b, uint32_t def) {
  if (!b.len)
    return def;
  uint32_t n = 0;
  for (uint32_t i = 0; i < b.len && b.ptr[i] >= '0' && b.ptr[i] <= '9'; i++)
    n = n * 10 + b.ptr[i] - '0';
  return n;
}
static int32_t create(const tb_part_v1_host *h, tb_part_v1_bytes b,
                      void **out) {
  if (!h || h->abi != 1 || h->size < sizeof(*h) || !out)
    return -1;
  for (unsigned i = 0; i < 256; i++)
    if (!__atomic_test_and_set(&occupied[i], __ATOMIC_ACQUIRE)) {
      Counter *c = &pool[i];
      tb_part_v1_bytes e = field(b, "edge");
      *c = (Counter){.host = h,
                     .threshold = integer(field(b, "threshold"), 5),
                     .ms = integer(field(b, "auto_reset_ms"), 0),
                     .edge = prefix(e, "\"falling\"") ? 1
                             : prefix(e, "\"both\"")  ? 2
                                                      : 0,
                     .low = prefix(field(b, "active_low_alarm"), "true")};
      *out = c;
      return 0;
    }
  return -2;
}
static void destroy(void *v) {
  __atomic_clear(&occupied[(Counter *)v - pool], __ATOMIC_RELEASE);
}
static int32_t update(Counter *c) {
  uint8_t alarm = c->force || c->count >= c->threshold;
  if (alarm == c->alarm)
    return 0;
  int r = c->host->drive_digital(c->host->ctx, 2, alarm ^ c->low);
  if (!r)
    c->alarm = alarm;
  return r;
}
static int32_t clear(Counter *c) {
  int r = c->host->cancel_timer(c->host->ctx, 1);
  if (r)
    return r;
  c->count = 0;
  return update(c);
}
static int32_t reset(void *v, uint64_t t) {
  (void)t;
  Counter *c = v;
  c->total = c->windows = 0;
  c->in = c->rst = TB_PART_HIZ;
  c->force = 0;
  c->alarm = 2;
  return clear(c);
}
static int32_t digital(void *v, uint64_t t, uint32_t p, uint32_t level) {
  Counter *c = v;
  if (p > 1 || level > 3)
    return -1;
  uint8_t *line = p ? &c->rst : &c->in;
  unsigned prev = *line;
  *line = level;
  if (prev > 1 || level > 1 || level == prev)
    return 0;
  if (p)
    return level ? clear(c) : 0;
  if (c->edge != 2 && level == c->edge)
    return 0;
  if (!c->count && c->ms) {
    uint64_t delta = (uint64_t)c->ms * 1000000;
    if (UINT64_MAX - t < delta)
      return -1;
    int r = c->host->arm_timer(c->host->ctx, 1, t + delta);
    if (r)
      return r;
  }
  if (c->count < UINT64_MAX)
    c->count++;
  if (c->total < UINT64_MAX)
    c->total++;
  return update(c);
}
static int32_t timer(void *v, uint64_t t, uint32_t token) {
  (void)t;
  Counter *c = v;
  if (token != 1)
    return -1;
  c->count = 0;
  if (c->windows < UINT64_MAX)
    c->windows++;
  return update(c);
}
static int32_t input(void *v, uint64_t t, tb_part_v1_bytes b) {
  (void)t;
  Counter *c = v;
  tb_part_v1_bytes k = field(b, "key");
  if (prefix(k, "\"reset\""))
    return clear(c);
  if (!prefix(k, "\"force_alarm\""))
    return -1;
  tb_part_v1_bytes val = field(b, "value");
  if (!prefix(val, "true") && !prefix(val, "false"))
    return -1;
  c->force = prefix(val, "true");
  return update(c);
}
static void put64(uint8_t *p, uint64_t n) {
  for (int i = 0; i < 8; i++) {
    p[i] = (uint8_t)n;
    n >>= 8;
  }
}
static uint64_t get64(const uint8_t *p) {
  uint64_t n = 0;
  for (int i = 7; i >= 0; i--)
    n = (n << 8) | p[i];
  return n;
}
/* Version, three LE u64 counters, sampled IN/RST, force, alarm. Immutable
 * configuration is part of the enclosing board identity. */
static int32_t snapshot(void *v, tb_part_v1_out o) {
  Counter *c = v;
  *o.used = 29;
  if (o.cap < 29 || !o.ptr)
    return 1;
  uint8_t *p = o.ptr;
  p[0] = 1;
  put64(p + 1, c->count);
  put64(p + 9, c->total);
  put64(p + 17, c->windows);
  p[25] = c->in;
  p[26] = c->rst;
  p[27] = c->force;
  p[28] = c->alarm;
  return 0;
}
static int32_t restore(void *v, tb_part_v1_bytes b) {
  Counter *c = v;
  const uint8_t *p = b.ptr;
  if (b.len != 29 || p[0] != 1 || p[25] > 3 || p[26] > 3 || p[27] > 1 ||
      p[28] != (p[27] || get64(p + 1) >= c->threshold))
    return -1;
  c->count = get64(p + 1);
  c->total = get64(p + 9);
  c->windows = get64(p + 17);
  c->in = p[25];
  c->rst = p[26];
  c->force = p[27];
  c->alarm = p[28];
  return 0;
}
static char *append(char *p, const char *s) {
  while (*s)
    *p++ = *s++;
  return p;
}
static char *num(char *p, uint64_t n) {
  if (n >= 10)
    p = num(p, n / 10);
  *p++ = '0' + n % 10;
  return p;
}
static int32_t view(void *v, tb_part_v1_out o) {
  Counter *c = v;
  char buf[200], *p = buf;
  p = num(append(p, "{\"count\":"), c->count);
  p = num(append(p, ",\"threshold\":"), c->threshold);
  p = append(append(p, ",\"alarm\":"), c->alarm ? "true" : "false");
  p = num(append(p, ",\"window_resets\":"), c->windows);
  p = append(append(p, ",\"edge\":\""), c->edge == 0   ? "rising"
                                        : c->edge == 1 ? "falling"
                                                       : "both");
  p = append(append(p, "\",\"force_alarm\":"), c->force ? "true}" : "false}");
  *o.used = p - buf;
  if (o.cap < *o.used || !o.ptr)
    return 1;
  for (unsigned i = 0; i < *o.used; i++)
    o.ptr[i] = buf[i];
  return 0;
}
static const tb_part_v1_port ports[] = {
    {SPAN("IN"), 1, 1}, {SPAN("RST"), 1, 1}, {SPAN("ALARM"), 1, 2}};
static const tb_part_v1_descriptor descriptor = {1,
                                                 sizeof(descriptor),
                                                 1,
                                                 SPAN("pulse_counter"),
                                                 SPAN(schema),
                                                 ports,
                                                 3,
                                                 create,
                                                 destroy,
                                                 reset,
                                                 digital,
                                                 NULL,
                                                 NULL,
                                                 timer,
                                                 snapshot,
                                                 restore,
                                                 view,
                                                 input};
const tb_part_v1_descriptor *tb_part_v1_get_descriptor(void) {
  return &descriptor;
}
#include "tb_part_v1_wasm_shim.h"

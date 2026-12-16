/* Common tb-part/1 plumbing. Each module defines State and its callbacks. */
#pragma once
#include "tb_part_v1.h"
#include <stddef.h>
#include <stdint.h>
#define SPAN(s) {(const uint8_t *)(s), sizeof(s) - 1}
#define PIN(name, dir) {SPAN(name), TB_PART_PORT_DIGITAL, dir}
#define MODEL(id, title)                                                                           \
  static const char schema[] =                                                                     \
      "{\"display_name\":\"" title "\",\"widget\":\"telemetry\",\"params\":{}}";                   \
  static const char model[] = id
/* No libc imports. */
void *memset(void *a, int val, size_t n) {
  uint8_t *p = a;
  while (n--)
    *p++ = (uint8_t)val;
  return a;
}
void *memcpy(void *dst, const void *src, size_t n) {
  uint8_t *p = dst;
  const uint8_t *q = src;
  while (n--)
    *p++ = *q++;
  return dst;
}
typedef struct {
  const tb_part_v1_host *host;
  State s;
} Device;
static Device pool[8];
static int32_t create(const tb_part_v1_host *h, tb_part_v1_bytes params, void **out) {
  (void)params;
  for (unsigned i = 0; i < 8; i++)
    if (!pool[i].host) {
      pool[i].host = h;
      memset(&pool[i].s, 0, sizeof(State));
      *out = pool + i;
      return 0;
    }
  return TB_PART_ERR_LIMIT;
}
static void destroy(void *v) { ((Device *)v)->host = NULL; }
static int drive(Device *d, unsigned p, unsigned x) {
  return d->host->drive_digital(d->host->ctx, p, x);
}
static int32_t snapshot(void *v, tb_part_v1_out out) {
  *out.used = sizeof(State);
  if (out.cap < sizeof(State))
    return 1;
  memcpy(out.ptr, &((Device *)v)->s, sizeof(State));
  return 0;
}
static int32_t restore(void *v, tb_part_v1_bytes b) {
  if (b.len != sizeof(State))
    return -1;
  memcpy(&((Device *)v)->s, b.ptr, b.len);
  return 0;
}
static void add(tb_part_v1_out o, char c) {
  if (*o.used < o.cap)
    o.ptr[*o.used] = (uint8_t)c;
  (*o.used)++;
}
static void text(tb_part_v1_out o, const char *s) {
  while (*s)
    add(o, *s++);
}
static void number(tb_part_v1_out o, uint32_t n) {
  if (n >= 10)
    number(o, n / 10);
  add(o, '0' + n % 10);
}
static void field(tb_part_v1_out o, const char *name, uint32_t value) {
  add(o, *o.used ? ',' : '{');
  add(o, '"');
  text(o, name);
  text(o, "\":");
  number(o, value);
}
static int finish(tb_part_v1_out o) {
  add(o, '}');
  return *o.used > o.cap ? 1 : 0;
}
#define EXPORT_PART(timer_fn)                                                                      \
  static const tb_part_v1_descriptor desc = {.abi = 1,                                             \
                                             .size = sizeof(desc),                                 \
                                             .state_version = 1,                                   \
                                             .id = SPAN(model),                                    \
                                             .params_schema_json = SPAN(schema),                   \
                                             .ports = ports,                                       \
                                             .port_count = sizeof(ports) / sizeof(*ports),         \
                                             .create = create,                                     \
                                             .destroy = destroy,                                   \
                                             .reset = reset,                                       \
                                             .on_digital = digital,                                \
                                             .on_timer = timer_fn,                                 \
                                             .snapshot = snapshot,                                 \
                                             .restore = restore,                                   \
                                             .view_json = view};                                   \
  const tb_part_v1_descriptor *tb_part_v1_get_descriptor(void) { return &desc; }

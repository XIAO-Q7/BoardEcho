/* Include once, after the plugin implementation. All pointers below belong to
 * this module. The embedding host copies spans and uses opaque slot numbers. */
#ifndef TB_PART_V1_WASM_SHIM_H
#define TB_PART_V1_WASM_SHIM_H
#ifdef TB_PART_WASM_SHIM
#include "tb_part_v1.h"
#include <stddef.h>
#define TB_EXPORT(f) __attribute__((export_name(#f))) f
#define TB_IMPORT(f) __attribute__((import_module("tb_host"), import_name(#f)))
TB_IMPORT(drive_digital) int32_t tb_d(void *, uint32_t, uint32_t);
TB_IMPORT(drive_analog) int32_t tb_a(void *, uint32_t, int32_t);
TB_IMPORT(send_serial)
int32_t tb_s(void *, uint32_t, const uint8_t *, uint32_t);
TB_IMPORT(arm_timer) int32_t tb_t(void *, uint32_t, uint64_t);
TB_IMPORT(cancel_timer) int32_t tb_c(void *, uint32_t);
static int32_t tb_serial(void *c, uint32_t p, tb_part_v1_bytes b) {
  return tb_s(c, p, b.ptr, b.len);
}
static uint64_t tb_arena[131076];
static uint32_t tb_top;
void *TB_EXPORT(tb_wasm_alloc)(uint32_t n) {
  if (n > sizeof(tb_arena) - 8)
    return NULL;
  uint32_t end = tb_top + 8 + ((n + 7) & ~7u);
  if (end > sizeof(tb_arena))
    return NULL;
  uint64_t *p = &tb_arena[tb_top / 8];
  *p = end;
  tb_top = end;
  return p + 1;
}
/* Scratch allocations are released in reverse order by the caller. */
void TB_EXPORT(tb_wasm_free)(void *ptr) {
  if (ptr) {
    uint64_t *p = (uint64_t *)ptr - 1;
    if (*p == tb_top)
      tb_top = (uint32_t)(p - tb_arena) * 8;
  }
}
#define TB_DESC (tb_part_v1_get_descriptor())
uint32_t TB_EXPORT(tb_part_wasm_abi)(void) { return TB_DESC->abi; }
typedef struct {
  uint8_t *p;
  uint32_t cap, n;
} tb_writer;
static void tb_put(tb_writer *w, uint8_t c) {
  if (w->p && w->n < w->cap)
    w->p[w->n] = c;
  w->n++;
}
static void tb_text(tb_writer *w, const char *s) {
  while (*s)
    tb_put(w, *s++);
}
static void tb_num(tb_writer *w, uint64_t n) {
  if (n >= 10)
    tb_num(w, n / 10);
  tb_put(w, '0' + n % 10);
}
static int tb_quote(tb_writer *w, tb_part_v1_bytes b) {
  if (b.len > 256)
    return -1;
  tb_put(w, '"');
  for (uint32_t i = 0; i < b.len; i++) {
    uint8_t c = b.ptr[i];
    if (c < 32)
      return -1;
    if (c == '"' || c == '\\')
      tb_put(w, '\\');
    tb_put(w, c);
  }
  tb_put(w, '"');
  return 0;
}
static int tb_describe(tb_writer *w) {
  const tb_part_v1_descriptor *d = TB_DESC;
  if (!d || d->abi != 1 ||
      d->size < offsetof(tb_part_v1_descriptor, on_input) || !d->create ||
      !d->destroy || !d->reset || !d->snapshot || !d->restore ||
      !d->view_json || (d->port_count && !d->ports) || d->port_count > 256 ||
      d->params_schema_json.len > 65536)
    return -1;
  tb_text(w, "{\"abi\":1,\"id\":");
  if (tb_quote(w, d->id))
    return -1;
  tb_text(w, ",\"state_version\":");
  tb_num(w, d->state_version);
  tb_text(w, ",\"ports\":[");
  for (uint32_t i = 0; i < d->port_count; i++) {
    const tb_part_v1_port *p = d->ports + i;
    if (i)
      tb_put(w, ',');
    tb_text(w, "{\"name\":");
    if (tb_quote(w, p->name))
      return -1;
    tb_text(w, ",\"kind\":");
    tb_num(w, p->kind);
    tb_text(w, ",\"direction\":");
    tb_num(w, p->direction);
    tb_put(w, '}');
  }
  tb_text(w, "],\"params_schema_json\":");
  for (uint32_t i = 0; i < d->params_schema_json.len; i++)
    tb_put(w, d->params_schema_json.ptr[i]);
  tb_put(w, '}');
  return 0;
}
int32_t TB_EXPORT(tb_part_wasm_descriptor_json)(uint8_t *p, uint32_t cap,
                                                uint32_t *used) {
  tb_writer w = {0};
  if (tb_describe(&w))
    return -1;
  *used = w.n;
  if (cap < w.n)
    return 1;
  w = (tb_writer){p, cap, 0};
  return tb_describe(&w);
}
static struct {
  tb_part_v1_host host;
  void *instance;
} tb_slots[256];
int32_t TB_EXPORT(tb_part_wasm_create)(uint32_t ctx, const uint8_t *p,
                                       uint32_t len) {
  for (unsigned i = 0; i < 256; i++)
    if (!tb_slots[i].instance) {
      tb_slots[i].host = (tb_part_v1_host){1,
                                           sizeof(tb_part_v1_host),
                                           (void *)(uintptr_t)ctx,
                                           tb_d,
                                           tb_a,
                                           tb_serial,
                                           tb_t,
                                           tb_c};
      int rc = TB_DESC->create(&tb_slots[i].host, (tb_part_v1_bytes){p, len},
                               &tb_slots[i].instance);
      return rc || !tb_slots[i].instance ? -1 : (int)i + 1;
    }
  return -2;
}
#define TB_INST ((h > 0 && h <= 256) ? tb_slots[h - 1].instance : NULL)
void TB_EXPORT(tb_part_wasm_destroy)(uint32_t h) {
  if (TB_INST) {
    TB_DESC->destroy(TB_INST);
    tb_slots[h - 1].instance = NULL;
  }
}
#define TB_CALL(f, ...)                                                        \
  ((TB_INST && TB_DESC->f) ? TB_DESC->f(TB_INST, __VA_ARGS__)                  \
                           : TB_PART_ERR_UNSUPPORTED)
int32_t TB_EXPORT(tb_part_wasm_reset)(uint32_t h, uint64_t t) {
  return TB_CALL(reset, t);
}
int32_t TB_EXPORT(tb_part_wasm_on_digital)(uint32_t h, uint64_t t, uint32_t p,
                                           uint32_t v) {
  return TB_CALL(on_digital, t, p, v);
}
int32_t TB_EXPORT(tb_part_wasm_on_analog)(uint32_t h, uint64_t t, uint32_t p,
                                          int32_t v) {
  return TB_CALL(on_analog, t, p, v);
}
int32_t TB_EXPORT(tb_part_wasm_on_serial)(uint32_t h, uint64_t t, uint32_t port,
                                          const uint8_t *p, uint32_t n) {
  return TB_CALL(on_serial, t, port, ((tb_part_v1_bytes){p, n}));
}
int32_t TB_EXPORT(tb_part_wasm_on_timer)(uint32_t h, uint64_t t,
                                         uint32_t token) {
  return TB_CALL(on_timer, t, token);
}
int32_t TB_EXPORT(tb_part_wasm_on_input)(uint32_t h, uint64_t t,
                                         const uint8_t *p, uint32_t n) {
  if (TB_DESC->size <
      offsetof(tb_part_v1_descriptor, on_input) + sizeof(TB_DESC->on_input))
    return -3;
  return TB_CALL(on_input, t, ((tb_part_v1_bytes){p, n}));
}
int32_t TB_EXPORT(tb_part_wasm_restore)(uint32_t h, const uint8_t *p,
                                        uint32_t n) {
  return TB_CALL(restore, ((tb_part_v1_bytes){p, n}));
}
#define TB_OUT(f)                                                              \
  int32_t TB_EXPORT(tb_part_wasm_##f)(uint32_t h, uint8_t *p, uint32_t n,      \
                                      uint32_t *u) {                           \
    return TB_CALL(f, ((tb_part_v1_out){p, n, u}));                            \
  }
TB_OUT(snapshot)
TB_OUT(view_json)
#endif
#endif

/* SSD1306 128x64: I2C control stream and page/horizontal/vertical RAM access. */
#include "twi.h"
typedef struct {
  Twi bus;
  uint8_t reset, control, co, data, cmd, need, mode, x, x0, x1, page, p0, p1, on, inverse, all,
      flipx, flipy, start, offset, ram[1024];
  uint32_t writes, unsupported;
} State;
#include "device.h"
MODEL("ssd1306", "SSD1306");
static const tb_part_v1_port ports[] = {PIN("SCL", 1), PIN("SDA", 3), PIN("RST", 1)};
#define ADDRESS 0x3c
static void defaults(State *s) {
  idle(&s->bus);
  s->mode = 2;
  s->x1 = 127;
  s->p1 = 7;
  s->reset = 1;
}
static int32_t reset(void *v, uint64_t now) {
  (void)now;
  Device *d = v;
  memset(&d->s, 0, sizeof(State));
  defaults(&d->s);
  return drive(d, 1, 2);
}
static int select_device(Device *d, uint64_t t, int read) {
  (void)t;
  d->s.control = 1;
  return !read && d->s.reset;
}
static void command(State *s, uint8_t x) {
  if (s->need) {
    s->need--;
    switch (s->cmd) {
    case 0x20:
      if (x <= 2)
        s->mode = x;
      break;
    case 0x21:
      if (s->need)
        s->x = s->x0 = x & 127;
      else
        s->x1 = x & 127;
      break;
    case 0x22:
      if (s->need)
        s->page = s->p0 = x & 7;
      else
        s->p1 = x & 7;
      break;
    case 0xd3:
      s->offset = x & 63;
      break;
    }
    return;
  }
  s->cmd = x;
  if (x < 16)
    s->x = (s->x & 0x70) | x;
  else if (x < 32)
    s->x = (s->x & 15) | ((x & 7) << 4);
  else if ((x & 0xf8) == 0xb0)
    s->page = x & 7;
  else if ((x & 0xc0) == 0x40)
    s->start = x & 63;
  else
    switch (x) {
    case 0xae:
    case 0xaf:
      s->on = x & 1;
      break;
    case 0xa6:
    case 0xa7:
      s->inverse = x & 1;
      break;
    case 0xa4:
    case 0xa5:
      s->all = x & 1;
      break;
    case 0xa0:
    case 0xa1:
      s->flipx = x & 1;
      break;
    case 0xc0:
    case 0xc8:
      s->flipy = (x >> 3) & 1;
      break;
    case 0x21:
    case 0x22:
      s->need = 2;
      break;
    case 0x20:
    case 0x81:
    case 0x8d:
    case 0xa8:
    case 0xd3:
    case 0xd5:
    case 0xd9:
    case 0xda:
    case 0xdb:
      s->need = 1;
      break;
    case 0xe3:
    case 0x2e:
      break;
    default:
      s->unsupported++;
    }
}
static int receive(Device *d, uint64_t t, uint8_t x) {
  (void)t;
  State *s = &d->s;
  if (s->control) {
    s->control = 0;
    s->co = x >> 7;
    s->data = (x >> 6) & 1;
    return 1;
  }
  s->control = s->co;
  if (!s->data)
    command(s, x);
  else {
    s->ram[s->page * 128 + s->x] = x;
    s->writes++;
    if (s->mode == 2)
      s->x = (s->x + 1) & 127;
    else if (s->mode == 0) {
      if (++s->x > s->x1) {
        s->x = s->x0;
        if (++s->page > s->p1)
          s->page = s->p0;
      }
    } else if (++s->page > s->p1) {
      s->page = s->p0;
      if (++s->x > s->x1)
        s->x = s->x0;
    }
  }
  return 1;
}
static uint8_t transmit(Device *d, uint64_t t) {
  (void)d;
  (void)t;
  return 255;
}
#include "twi.inc"
static int32_t digital(void *v, uint64_t t, uint32_t p, uint32_t level) {
  Device *d = v;
  if (p == 2) {
    if (level == 0) {
      uint8_t ram[1024];
      memcpy(ram, d->s.ram, 1024);
      reset(v, t);
      memcpy(d->s.ram, ram, 1024);
      d->s.reset = 0;
    } else
      d->s.reset = level == 1;
    return 0;
  }
  return bus(d, t, p, level);
}
static int32_t view(void *v, tb_part_v1_out o) {
  State *s = &((Device *)v)->s;
  *o.used = 0;
  field(o, "written", s->writes);
  field(o, "on", s->on);
  field(o, "unsupported", s->unsupported);
  text(o, ",\"mono128x64\":\"");
  const char hex[] = "0123456789abcdef";
  if (o.cap == 0)
    *o.used += 2048;
  else
    for (int i = 0; i < 1024; i++) {
      unsigned b = 0;
      if (s->on) {
        unsigned x = (i % 128) ^ (s->flipx ? 127 : 0);
        if (!s->flipy && !s->start && !s->offset)
          b = s->ram[(i & ~127) + x];
        else
          for (int j = 0; j < 8; j++) {
            int y = (i / 128) * 8 + j;
            int r = ((s->flipy ? 63 - y : y) + s->start - s->offset) & 63;
            b |= ((s->ram[128 * (r >> 3) + x] >> (r & 7)) & 1) << j;
          }
        if (s->all)
          b = 255;
        else if (s->inverse)
          b ^= 255;
      }
      add(o, hex[b >> 4]);
      add(o, hex[b & 15]);
    }
  add(o, '"');
  return finish(o);
}
EXPORT_PART(NULL)
#include "tb_part_v1_wasm_shim.h"

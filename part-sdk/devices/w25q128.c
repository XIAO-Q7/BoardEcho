/* W25Q128FV, SPI 1-1-1. Track programmed pages sparsely across 24-bit space.
 * Do not silently alias or discard data when the local model limit is reached. */
#include <stdint.h>
#define PAGES 16
#define MASK 0xffffffu
typedef struct {
  uint16_t id;
  uint8_t valid, data[256];
} Page;
typedef struct {
  Page pages[PAGES];
  uint8_t buf[256], cs, clk, mosi, opcode, shift, wel, busy, reset_en, asleep, op;
  uint32_t bits, address, pending, programs, erases, polls, unsupported;
  uint64_t deadline;
} State;
#include "device.h"
MODEL("w25q128", "W25Q128FV");
static const tb_part_v1_port ports[] = {PIN("CLK", 1), PIN("MOSI", 1), PIN("CS", 1),
                                        PIN("MISO", 2)};
static Page *page(State *s, uint32_t addr, int allocate) {
  Page *empty = NULL;
  for (unsigned i = 0; i < PAGES; i++) {
    Page *p = s->pages + i;
    if (!p->valid)
      empty = p;
    else if (p->id == (addr >> 8))
      return p;
  }
  if (!allocate || !empty)
    return NULL;
  empty->valid = 1;
  empty->id = addr >> 8;
  memset(empty->data, 255, 256);
  return empty;
}
static int32_t reset(void *v, uint64_t t) {
  (void)t;
  Device *d = v;
  memset(&d->s, 0, sizeof(State));
  d->s.cs = 1;
  return drive(d, 3, 2);
}
static int32_t timer(void *v, uint64_t now, uint32_t token) {
  State *s = &((Device *)v)->s;
  if (token != 1 || !s->busy || now < s->deadline)
    return 0;
  if (s->op == 2) {
    Page *p = page(s, s->pending, 1);
    if (!p)
      return TB_PART_ERR_LIMIT;
    for (unsigned i = 0; i < 256; i++)
      p->data[i] &= s->buf[i];
    s->programs++;
  } else if (s->op == 0x20) {
    for (int i = 0; i < PAGES; i++)
      if ((s->pages[i].id >> 4) == (s->pending >> 12))
        s->pages[i].valid = 0;
    s->erases++;
  }
  s->busy = 0;
  s->wel = 0;
  return 0;
}
static void byte_in(State *s, unsigned n, uint8_t x) {
  if (n == 0) {
    s->opcode = x;
    if (s->asleep && x != 0xab)
      s->opcode = 0;
    if (s->busy && x != 5 && x != 0x35 && x != 0x15)
      s->opcode = 0;
    if (s->opcode == 2 && s->wel)
      memset(s->buf, 255, 256);
    if (x == 5 && s->busy)
      s->polls++;
    return;
  }
  if (n <= 3)
    s->address = (s->address << 8) | x;
  else if (s->opcode == 2 && s->wel)
    s->buf[(s->address + n - 4) & 255] = x;
}
static int output(State *s, unsigned n) {
  switch (s->opcode) {
  case 5:
    return s->busy | s->wel << 1;
  case 0x35:
  case 0x15:
    return 0;
  case 0x9f:
    return n == 1 ? 0xef : n == 2 ? 0x40 : n == 3 ? 0x18 : -1;
  case 0x90:
    return n < 4 ? -1 : ((n + s->address) & 1) ? 0x17 : 0xef;
  case 0xab:
    return n < 4 ? -1 : 0x17;
  case 3:
  case 0x0b: {
    unsigned head = s->opcode == 3 ? 4 : 5;
    if (n < head)
      return -1;
    unsigned addr = (s->address + n - head) & MASK;
    Page *p = page(s, addr, 0);
    return p ? p->data[addr & 255] : 255;
  }
  default:
    return -1;
  }
}
static int finish_command(Device *d, uint64_t now) {
  State *s = &d->s;
  unsigned n = s->bits / 8;
  if (s->bits % 8 || !n)
    return 0;
  if (s->opcode != 0x99 && s->opcode != 0x66)
    s->reset_en = 0;
  switch (s->opcode) {
  case 6:
  case 4:
    if (n == 1)
      s->wel = s->opcode == 6;
    break;
  case 0x66:
    s->reset_en = n == 1;
    break;
  case 0x99:
    if (s->reset_en && n == 1)
      s->wel = 0;
    s->reset_en = 0;
    break;
  case 0xb9:
    if (n == 1)
      s->asleep = 1;
    break;
  case 0xab:
    s->asleep = 0;
    break;
  case 2:
  case 0x20:
    if (!s->wel || (s->opcode == 2 ? n < 5 : n != 4))
      break;
    s->op = s->opcode;
    s->pending = s->address;
    s->busy = 1;
    s->deadline = now + (s->op == 2 ? 700000u : 45000000u);
    return d->host->arm_timer(d->host->ctx, 1, s->deadline);
  case 0:
  case 5:
  case 0x35:
  case 0x15:
  case 0x9f:
  case 0x90:
  case 3:
  case 0x0b:
    break;
  default:
    s->unsupported++;
  }
  return 0;
}
static int32_t digital(void *v, uint64_t now, uint32_t pin, uint32_t level) {
  Device *d = v;
  State *s = &d->s;
  if (pin == 2) {
    if (s->cs == level)
      return 0;
    unsigned prev = s->cs;
    s->cs = level;
    if (!level) {
      s->bits = s->shift = s->opcode = s->address = 0;
      return 0;
    }
    if (drive(d, 3, 2))
      return -1;
    return !prev && level == 1 ? finish_command(d, now) : 0;
  }
  if (pin == 1) {
    s->mosi = level == 1;
    return 0;
  }
  if (pin || s->clk == level)
    return 0;
  s->clk = level;
  if (s->cs || level > 1)
    return 0;
  if (level) {
    s->shift = (s->shift << 1) | s->mosi;
    if (!(++s->bits % 8))
      byte_in(s, s->bits / 8 - 1, s->shift);
  } else if (s->bits >= 8) {
    int x = output(s, s->bits / 8);
    return drive(d, 3, x < 0 ? 2 : (x >> (7 - s->bits % 8)) & 1);
  }
  return 0;
}
static int32_t view(void *v, tb_part_v1_out o) {
  State *s = &((Device *)v)->s;
  *o.used = 0;
  field(o, "busy", s->busy);
  field(o, "programs", s->programs);
  field(o, "erases", s->erases);
  field(o, "busy_reads", s->polls);
  field(o, "unsupported", s->unsupported);
  return finish(o);
}
EXPORT_PART(timer)
#include "tb_part_v1_wasm_shim.h"

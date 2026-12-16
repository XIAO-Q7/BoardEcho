#define USE_SPI
#include "board.h"
#include "driver_w25qxx.h"
static uint8_t xfer(uint8_t x) {
  uint8_t y = 0;
  for (int i = 7; i >= 0; i--) {
    put(1, (x >> i) & 1);
    put(0, 1);
    y = (y << 1) | PIN(3);
    put(0, 0);
  }
  return y;
}
static uint8_t spi(uint8_t cmd, uint8_t cl, uint32_t addr, uint8_t al, uint8_t an, uint32_t alt,
                   uint8_t ml, uint8_t mn, uint8_t dummy, uint8_t *in, uint32_t n, uint8_t *out,
                   uint32_t m, uint8_t width) {
  if (cmd || cl || addr || al || an || alt || ml || mn || dummy || width != 1)
    return 1;
  put(2, 0);
  while (n--)
    xfer(*in++);
  while (m--)
    *out++ = xfer(255);
  put(2, 1);
  return 0;
}
static int test(void) {
  static w25qxx_handle_t h;
  h.spi_qspi_init = h.spi_qspi_deinit = ready;
  h.spi_qspi_write_read = spi;
  h.debug_print = debug;
  h.delay_ms = delay_ms;
  h.delay_us = delay_us;
  if (w25qxx_set_type(&h, W25Q128) || w25qxx_set_interface(&h, W25QXX_INTERFACE_SPI) ||
      w25qxx_init(&h))
    return 0;
  uint8_t maker, code[2], a[] = {0x5a, 0xa5, 0xcc, 0x81}, b[] = {0xf0, 0xf0, 0xf0, 0xf0}, r[4];
  if (w25qxx_get_jedec_id(&h, &maker, code))
    return 0;
  results[0] = maker << 16 | code[0] << 8 | code[1];
  if (results[0] != 0xef4018)
    return 0;
  /* LibDriver page_program requires a 256-byte aligned start address. */
  const uint32_t p = 0x012300;
  if (w25qxx_page_program(&h, p, a, 4) || w25qxx_read(&h, p, r, 4))
    return 0;
  for (int i = 0; i < 4; i++)
    if (a[i] != r[i])
      return 0;
  results[1] = r[0];
  if (w25qxx_page_program(&h, p, b, 4) || w25qxx_read(&h, p, r, 4))
    return 0;
  for (int i = 0; i < 4; i++)
    if ((a[i] & b[i]) != r[i])
      return 0;
  results[2] = r[0];
  if (w25qxx_sector_erase_4k(&h, p & ~4095u) || w25qxx_read(&h, p, r, 4))
    return 0;
  results[3] = r[0];
  for (int i = 0; i < 4; i++)
    if (r[i] != 255)
      return 0;
  return 1;
}

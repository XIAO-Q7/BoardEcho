#include "board.h"
#include "driver_ssd1306.h"
static uint8_t reset_line(uint8_t value) {
  put(2, value);
  return 0;
}
static uint8_t unused_spi(uint8_t *b, uint16_t n) {
  (void)b;
  (void)n;
  return 1;
}
static uint8_t unused_dc(uint8_t b) {
  (void)b;
  return 1;
}
static ssd1306_handle_t h;
uint8_t image[1024];
static int test(void) {
  h.iic_init = h.iic_deinit = h.spi_init = h.spi_deinit = h.spi_cmd_data_gpio_init =
      h.spi_cmd_data_gpio_deinit = h.reset_gpio_init = h.reset_gpio_deinit = ready;
  h.iic_write = write_i2c;
  h.reset_gpio_write = reset_line;
  h.spi_cmd_data_gpio_write = unused_dc;
  h.spi_write_cmd = unused_spi;
  h.debug_print = debug;
  h.delay_ms = delay_ms;
  if (ssd1306_set_interface(&h, SSD1306_INTERFACE_IIC) ||
      ssd1306_set_addr_pin(&h, SSD1306_ADDR_SA0_0) || ssd1306_init(&h))
    return 0;
  uint8_t init[] = {0xae, 0xd5, 0x80, 0xa8, 63,  0xd3, 0,    0x40, 0x8d, 0x14, 0xa0,
                    0xc0, 0xda, 0x12, 0x81, 127, 0xd9, 0xf1, 0xdb, 0x40, 0xa4, 0xa6};
  if (ssd1306_write_cmd(&h, init, sizeof init) ||
      ssd1306_set_memory_addressing_mode(&h, SSD1306_MEMORY_ADDRESSING_MODE_PAGE))
    return 0;
  if (ssd1306_gram_write_string(&h, 11, 6, "TwinBench", 9, 1, SSD1306_FONT_24) ||
      ssd1306_gram_write_string(&h, 18, 40, "I2C  128x64", 11, 1, SSD1306_FONT_16))
    return 0;
  for (int x = 0; x < 128; x++) {
    ssd1306_gram_write_point(&h, x, 0, 1);
    ssd1306_gram_write_point(&h, x, 63, 1);
    if (x > 7 && x < 120)
      ssd1306_gram_write_point(&h, x, 34, 1);
  }
  for (int y = 0; y < 64; y++) {
    ssd1306_gram_write_point(&h, 0, y, 1);
    ssd1306_gram_write_point(&h, 127, y, 1);
  }
  for (unsigned p = 0; p < 8; p++) {
    uint8_t cmd[] = {0xb0 + p, 0, 0x10};
    for (unsigned x = 0; x < 128; x++)
      image[p * 128 + x] = h.gram[x][p];
    if (ssd1306_write_cmd(&h, cmd, 3) || ssd1306_write_data(&h, image + p * 128, 128))
      return 0;
  }
  return !ssd1306_set_display(&h, SSD1306_DISPLAY_ON);
}

/* PCF8574, A2..0 high, RS/RW/E/light on P0..3, LCD D4..7 on P4..7. */
#include "board.h"
static int nibble(unsigned data, unsigned rs) {
  uint8_t value = (data & 0xf0) | 8 | rs;
  return write_i2c(0x27 << 1, value | 4, &value, 1);
}
static int lcd(unsigned data, unsigned rs) { return nibble(data, rs) || nibble(data << 4, rs); }
static int line(unsigned address, const char *s) {
  if (lcd(address, 0))
    return 1;
  while (*s)
    if (lcd(*s++, 1))
      return 1;
  return 0;
}
static int test(void) {
  delay_ms(40);
  for (int i = 0; i < 3; ++i) {
    if (nibble(0x30, 0))
      return 0;
    delay_ms(i ? 1 : 5);
  }
  if (nibble(0x20, 0) || lcd(0x28, 0) || lcd(0x08, 0) || lcd(1, 0))
    return 0;
  delay_ms(2);
  return !lcd(6, 0) && !lcd(12, 0) && !line(0x80, "BoardEcho") && !line(0xc0, "LCD 16x2");
}

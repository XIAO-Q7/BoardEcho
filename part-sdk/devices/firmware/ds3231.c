#include "board.h"
#include "driver_ds3231.h"
static void event(uint8_t type) { (void)type; }
static int test(void) {
  ds3231_handle_t h = {.iic_init = ready,
                       .iic_deinit = ready,
                       .iic_write = write_i2c,
                       .iic_read = read_i2c,
                       .debug_print = debug,
                       .delay_ms = delay_ms,
                       .receive_callback = event};
  ds3231_time_t time = {.year = 2024,
                        .month = 2,
                        .date = 28,
                        .week = 3,
                        .hour = 23,
                        .minute = 59,
                        .second = 59,
                        .format = DS3231_FORMAT_24H};
  if (ds3231_init(&h) || ds3231_set_time(&h, &time))
    return 0;
  time.hour = time.minute = time.second = 0;
  time.date = 29;
  if (ds3231_set_alarm1(&h, &time, DS3231_ALARM1_MODE_DATE_HOUR_MINUTE_SECOND_MATCH) ||
      ds3231_set_alarm_interrupt(&h, DS3231_ALARM_1, DS3231_BOOL_TRUE))
    return 0;
  if (ds3231_get_time(&h, &time) || time.date != 28 || time.second != 59 || !PIN(3))
    return 0;
  results[0] = time.date;
  results[1] = time.second;
  delay_ms(1010);
  if (ds3231_get_time(&h, &time) || PIN(3))
    return 0;
  results[2] = time.date;
  results[3] = time.second;
  uint8_t status;
  if (ds3231_get_reg(&h, 15, &status, 1) || !(status & 1))
    return 0;
  results[4] = status;
  status &= ~1;
  if (ds3231_set_reg(&h, 15, &status, 1) || !PIN(3))
    return 0;
  return time.year == 2024 && time.month == 2 && time.date == 29 && time.week == 4 &&
         time.hour == 0 && time.minute == 0 && time.second == 0;
}

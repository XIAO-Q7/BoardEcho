#include "board.h"
#include "bme280.h"
static int8_t rd(uint8_t reg, uint8_t *p, uint32_t n, void *ctx) {
  return n > 65535 ? -1 : read_i2c(*(uint8_t *)ctx << 1, reg, p, n);
}
static int8_t wr(uint8_t reg, const uint8_t *p, uint32_t n, void *ctx) {
  return n > 65535 ? -1 : write_i2c(*(uint8_t *)ctx << 1, reg, (uint8_t *)p, n);
}
static void delay(uint32_t us, void *ctx) {
  (void)ctx;
  delay_us(us);
}
static int test(void) {
  uint8_t addr = BME280_I2C_ADDR_PRIM;
  struct bme280_dev d = {
      .intf = BME280_I2C_INTF, .read = rd, .write = wr, .delay_us = delay, .intf_ptr = &addr};
  if (bme280_init(&d))
    return 0;
  struct bme280_settings set = {.osr_t = 1, .osr_p = 1, .osr_h = 1};
  if (bme280_set_sensor_settings(BME280_SEL_OSR_TEMP | BME280_SEL_OSR_PRESS | BME280_SEL_OSR_HUM,
                                 &set, &d) ||
      bme280_set_sensor_mode(BME280_POWERMODE_FORCED, &d))
    return 0;
  uint8_t status = 0;
  uint32_t period = 0;
  if (bme280_get_regs(0xf3, &status, 1, &d) || !(status & 8))
    return 0;
  results[0] = status;
  if (bme280_cal_meas_delay(&period, &set))
    return 0;
  delay_us(period);
  if (bme280_get_regs(0xf3, &status, 1, &d) || status & 8)
    return 0;
  struct bme280_data data = {0};
  if (bme280_get_sensor_data(BME280_ALL, &data, &d))
    return 0;
  results[1] = data.temperature;
  results[2] = data.pressure;
  results[3] = data.humidity;
  results[4] = period;
  return data.temperature == 2508 && data.pressure > 10000000 && data.pressure < 10100000 &&
         data.humidity > 0 && data.humidity < 102400;
}

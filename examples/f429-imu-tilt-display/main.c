/* BoardEcho Example: STM32F429ZI 3D MPU-9250 IMU + ST7789 Artificial Horizon (Apache-2.0 / MIT).
 * Reads live 6-axis accelerometer + gyroscope registers from an MPU-9250 over
 * hardware I2C1 (PB8=SCL, PB9=SDA, addr 0x68) and renders a live bubble level,
 * artificial horizon, and 6-axis bar meters on a 64x48 ST7789 over SPI1.
 *
 * Drag the interactive 3D IMU widget in BoardEcho Workbench or adjust the
 * Gravity / Linear Accel / Gyro sliders to see the horizon, LEDs, and UART
 * telemetry react live!
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include "../common/stm32f429.h"

#define LCD_W 64u
#define LCD_H 48u
#define MPU_ADDR 0x68u

/* I2C1 helpers (PB8=SCL AF4, PB9=SDA AF4, open-drain with external pull-ups) */
static void i2c1_init(void) {
    RCC_AHB1ENR |= (1u << 1);  /* GPIOB */
    RCC_APB1ENR |= (1u << 21); /* I2C1 */
    GPIO_OTYPER(GPIOB_BASE) |= (1u << 8) | (1u << 9);
    gpio_af(GPIOB_BASE, 8, 4);
    gpio_af(GPIOB_BASE, 9, 4);
    gpio_mode(GPIOB_BASE, 8, 2);
    gpio_mode(GPIOB_BASE, 9, 2);

    I2C1_CR1 = (1u << 15); /* SWRST */
    I2C1_CR1 = 0u;
    I2C1_CR2 = 16u;        /* 16 MHz PCLK1 */
    I2C1_CCR = 20u;        /* Fast deterministic bus clock */
    I2C1_TRISE = 17u;
    I2C1_CR1 = 1u;         /* PE */
}

static int i2c1_wait_sr1(uint32_t mask) {
    for (uint32_t t = 0; t < 200000u; t++) {
        uint32_t sr1 = I2C1_SR1;
        if (sr1 & mask) return 1;
        if (sr1 & (1u << 10)) { /* AF (NACK) */
            I2C1_SR1 = sr1 & ~(1u << 10);
            I2C1_CR1 |= (1u << 9); /* STOP */
            return 0;
        }
    }
    I2C1_CR1 |= (1u << 9);
    return 0;
}

static void i2c1_wait_idle(void) {
    for (uint32_t t = 0; t < 20000u; t++) {
        if ((I2C1_CR1 & (1u << 9)) == 0u && (I2C1_SR2 & (1u << 1)) == 0u) break;
    }
}

static int i2c1_write_reg(uint8_t addr, uint8_t reg, uint8_t val) {
    i2c1_wait_idle();
    I2C1_CR1 |= (1u << 8); /* START */
    if (!i2c1_wait_sr1(1u)) return 0;
    I2C1_DR = (uint32_t)(addr << 1);
    if (!i2c1_wait_sr1(2u)) return 0;
    (void)I2C1_SR1;
    (void)I2C1_SR2;

    if (!i2c1_wait_sr1(128u)) return 0; /* TXE */
    I2C1_DR = reg;
    if (!i2c1_wait_sr1(128u)) return 0;
    I2C1_DR = val;
    if (!i2c1_wait_sr1(4u)) return 0;   /* BTF */
    I2C1_CR1 |= (1u << 9);              /* STOP */
    i2c1_wait_idle();
    return 1;
}

static int i2c1_read_regs(uint8_t addr, uint8_t reg, uint8_t *out, uint32_t n) {
    if (n == 0u) return 1;
    i2c1_wait_idle();
    I2C1_CR1 |= (1u << 8); /* START */
    if (!i2c1_wait_sr1(1u)) return 0;
    I2C1_DR = (uint32_t)(addr << 1);
    if (!i2c1_wait_sr1(2u)) return 0;
    (void)I2C1_SR1;
    (void)I2C1_SR2;

    if (!i2c1_wait_sr1(128u)) return 0;
    I2C1_DR = reg;
    if (!i2c1_wait_sr1(4u)) return 0; /* BTF */

    /* Repeated START for read */
    I2C1_CR1 |= (1u << 10) | (1u << 8); /* ACK | START */
    if (!i2c1_wait_sr1(1u)) return 0;
    I2C1_DR = (uint32_t)((addr << 1) | 1u);
    if (!i2c1_wait_sr1(2u)) return 0;

    if (n == 1u) {
        I2C1_CR1 &= ~(1u << 10); /* NACK */
        (void)I2C1_SR1;
        (void)I2C1_SR2;
        I2C1_CR1 |= (1u << 9);   /* STOP */
        if (!i2c1_wait_sr1(64u)) return 0; /* RXNE */
        out[0] = (uint8_t)I2C1_DR;
        i2c1_wait_idle();
        return 1;
    }

    (void)I2C1_SR1;
    (void)I2C1_SR2;
    if (n == 2u) {
        I2C1_CR1 &= ~(1u << 10); /* NACK */
        if (!i2c1_wait_sr1(4u)) return 0; /* BTF */
        I2C1_CR1 |= (1u << 9);   /* STOP */
        out[0] = (uint8_t)I2C1_DR;
        out[1] = (uint8_t)I2C1_DR;
        i2c1_wait_idle();
        return 1;
    }

    /* RM0090 N >= 3 master-receive sequence (clean NACK + STOP on final byte) */
    for (uint32_t i = 0; i < n - 3u; i++) {
        if (!i2c1_wait_sr1(64u)) return 0; /* RXNE */
        out[i] = (uint8_t)I2C1_DR;
    }
    if (!i2c1_wait_sr1(4u)) return 0;      /* BTF: byte N-3 in DR, N-2 in shift */
    I2C1_CR1 &= ~(1u << 10);               /* clear ACK before reading N-3 */
    out[n - 3u] = (uint8_t)I2C1_DR;
    if (!i2c1_wait_sr1(4u)) return 0;      /* BTF: byte N-2 in DR, N-1 NACKed */
    I2C1_CR1 |= (1u << 9);                 /* STOP */
    out[n - 2u] = (uint8_t)I2C1_DR;
    out[n - 1u] = (uint8_t)I2C1_DR;
    i2c1_wait_idle();
    return 1;
}

static int32_t clamp_i32(int32_t v, int32_t lo, int32_t hi) {
    if (v < lo) return lo;
    if (v > hi) return hi;
    return v;
}

static int32_t abs_i32(int32_t v) { return v < 0 ? -v : v; }

static void render_horizon(int32_t ax_mg, int32_t ay_mg, int32_t az_mg,
                           int32_t gx_dps, int32_t gy_dps, int32_t gz_dps,
                           int ok) {
    /* Left 44x48 attitude gauge: center (22, 24) */
    int32_t bx = 22 + clamp_i32((ax_mg * 16) / 1000, -16, 16);
    int32_t by = 24 - clamp_i32((ay_mg * 16) / 1000, -16, 16);
    int32_t level = (abs_i32(ax_mg) < 160 && abs_i32(ay_mg) < 160 && az_mg > 700);
    int32_t freefall = (abs_i32(ax_mg) + abs_i32(ay_mg) + abs_i32(az_mg) < 350);

    /* Right 19x48 bar panel: top accel vertical bars (+-11 px), bottom gyro horizontal (+-7 px) */
    int32_t ax_bar = clamp_i32((ax_mg * 10) / 1000, -10, 10);
    int32_t ay_bar = clamp_i32((ay_mg * 10) / 1000, -10, 10);
    int32_t az_bar = clamp_i32((az_mg * 10) / 1000, -10, 10);

    int32_t gx_bar = clamp_i32((gx_dps * 7) / 180, -7, 7);
    int32_t gy_bar = clamp_i32((gy_dps * 7) / 180, -7, 7);
    int32_t gz_bar = clamp_i32((gz_dps * 7) / 180, -7, 7);

    int32_t pitch_px = clamp_i32((ay_mg * 16) / 1000, -16, 16);
    int32_t roll_num = clamp_i32(ax_mg, -1200, 1200);
    int32_t hy_col[44];
    for (int32_t x = 0; x < 44; x++) {
        hy_col[x] = 24 + pitch_px + ((x - 22) * roll_num) / 1000;
    }

    uint16_t c_sky     = freefall ? rgb565(96, 36, 128) : rgb565(26, 74, 124);
    uint16_t c_ground  = freefall ? rgb565(52, 22, 74)  : rgb565(92, 62, 34);
    uint16_t c_horizon = rgb565(232, 244, 252);
    uint16_t c_ring    = rgb565(74, 118, 142);
    uint16_t c_bubble  = level ? rgb565(88, 242, 160) : (freefall ? rgb565(255, 110, 210) : rgb565(250, 198, 72));
    uint16_t c_panel   = rgb565(14, 19, 27);
    uint16_t c_div     = rgb565(56, 74, 92);

    st7789_begin_window(0, 0, LCD_W - 1u, LCD_H - 1u);
    for (int32_t y = 0; y < (int32_t)LCD_H; y++) {
        for (int32_t x = 0; x < (int32_t)LCD_W; x++) {
            uint16_t px = c_panel;
            if (x < 44) {
                int32_t hy = hy_col[x];
                if (!ok) {
                    px = ((x ^ y) & 4) ? rgb565(120, 24, 24) : rgb565(40, 10, 10);
                } else if (y == hy) {
                    px = c_horizon;
                } else {
                    px = (y < hy) ? c_sky : c_ground;
                }

                int32_t dx0 = x - 22, dy0 = y - 24;
                int32_t r2 = dx0 * dx0 + dy0 * dy0;
                if (r2 >= 360 && r2 <= 420) px = c_ring;
                else if (r2 >= 80 && r2 <= 115) px = c_ring;
                else if ((dx0 == 0 && abs_i32(dy0) <= 4) || (dy0 == 0 && abs_i32(dx0) <= 4)) {
                    px = rgb565(180, 204, 222);
                }

                int32_t bdx = x - bx, bdy = y - by;
                int32_t br2 = bdx * bdx + bdy * bdy;
                if (br2 <= 13) {
                    px = (br2 <= 3) ? rgb565(255, 255, 255) : c_bubble;
                }
            } else if (x == 44) {
                px = c_div;
            } else if (y == 28) {
                px = c_div;
            } else if (y >= 3 && y <= 25) {
                int32_t mid = 14;
                if (y == mid) px = rgb565(64, 78, 92);
                if (x >= 47 && x <= 51) {
                    int32_t top = (ax_bar >= 0) ? (mid - ax_bar) : mid;
                    int32_t bot = (ax_bar >= 0) ? mid : (mid - ax_bar);
                    if (y >= top && y <= bot) px = rgb565(245, 112, 104);
                } else if (x >= 53 && x <= 57) {
                    int32_t top = (ay_bar >= 0) ? (mid - ay_bar) : mid;
                    int32_t bot = (ay_bar >= 0) ? mid : (mid - ay_bar);
                    if (y >= top && y <= bot) px = rgb565(92, 224, 148);
                } else if (x >= 59 && x <= 62) {
                    int32_t top = (az_bar >= 0) ? (mid - az_bar) : mid;
                    int32_t bot = (az_bar >= 0) ? mid : (mid - az_bar);
                    if (y >= top && y <= bot) px = rgb565(96, 178, 250);
                }
            } else if (y >= 31 && y <= 45) {
                int32_t cx = 54;
                if (x == cx) px = rgb565(64, 78, 92);
                int32_t bar = 0;
                uint16_t col = 0;
                if (y >= 32 && y <= 34)      { bar = gx_bar; col = rgb565(250, 152, 92); }
                else if (y >= 37 && y <= 39) { bar = gy_bar; col = rgb565(120, 232, 198); }
                else if (y >= 42 && y <= 44) { bar = gz_bar; col = rgb565(178, 146, 255); }
                if (col != 0) {
                    int32_t lo = (bar >= 0) ? cx : (cx + bar);
                    int32_t hi = (bar >= 0) ? (cx + bar) : cx;
                    if (x >= lo && x <= hi) px = col;
                }
            }
            st7789_push_px(px);
        }
    }
    st7789_end_window();
}

int main(void) {
    RCC_AHB1ENR |= (1u << 1) | (1u << 2) | (1u << 3);
    gpio_mode(GPIOB_BASE, 0, 1);  /* LD1 green: level */
    gpio_mode(GPIOB_BASE, 7, 1);  /* LD2 blue: X tilt */
    gpio_mode(GPIOB_BASE, 14, 1); /* LD3 red: Y tilt / free-fall */

    usart1_init();
    usart1_puts("F429 MPU-9250 3D IMU + ST7789 Horizon starting...\r\n");

    i2c1_init();
    uint8_t who = 0;
    int ok = i2c1_read_regs(MPU_ADDR, 0x75u, &who, 1u);
    usart1_puts("MPU9250 WHO_AM_I=");
    usart1_puti((int32_t)who);
    usart1_puts(ok && who == 0x71u ? " (OK)\r\n" : " (ERR)\r\n");

    /* Wake MPU-9250 (PWR_MGMT_1=0), +-250 dps, +-2g */
    (void)i2c1_write_reg(MPU_ADDR, 0x6Bu, 0x00u);
    (void)i2c1_write_reg(MPU_ADDR, 0x1Bu, 0x00u);
    (void)i2c1_write_reg(MPU_ADDR, 0x1Cu, 0x00u);

    st7789_init(LCD_W, LCD_H);

    int first = 1;
    int32_t last_ax = 99999, last_ay = 99999, last_az = 99999;
    int32_t last_gx = 99999, last_gy = 99999, last_gz = 99999;

    for (;;) {
        uint8_t raw[14] = {0};
        ok = i2c1_read_regs(MPU_ADDR, 0x3Bu, raw, 14u);

        int16_t ax_r = (int16_t)(((uint16_t)raw[0] << 8) | raw[1]);
        int16_t ay_r = (int16_t)(((uint16_t)raw[2] << 8) | raw[3]);
        int16_t az_r = (int16_t)(((uint16_t)raw[4] << 8) | raw[5]);
        int16_t gx_r = (int16_t)(((uint16_t)raw[8] << 8) | raw[9]);
        int16_t gy_r = (int16_t)(((uint16_t)raw[10] << 8) | raw[11]);
        int16_t gz_r = (int16_t)(((uint16_t)raw[12] << 8) | raw[13]);

        int32_t ax_mg = ((int32_t)ax_r * 1000) / 16384;
        int32_t ay_mg = ((int32_t)ay_r * 1000) / 16384;
        int32_t az_mg = ((int32_t)az_r * 1000) / 16384;
        int32_t gx_dps = (int32_t)gx_r / 131;
        int32_t gy_dps = (int32_t)gy_r / 131;
        int32_t gz_dps = (int32_t)gz_r / 131;

        int level = (abs_i32(ax_mg) < 160 && abs_i32(ay_mg) < 160 && az_mg > 700);
        gpio_set(GPIOB_BASE, 0, level);
        gpio_set(GPIOB_BASE, 7, abs_i32(ax_mg) >= 280);
        gpio_set(GPIOB_BASE, 14, abs_i32(ay_mg) >= 280 || az_mg < 250);

        int changed = first ||
            abs_i32(ax_mg - last_ax) > 12 ||
            abs_i32(ay_mg - last_ay) > 12 ||
            abs_i32(az_mg - last_az) > 12 ||
            abs_i32(gx_dps - last_gx) > 3 ||
            abs_i32(gy_dps - last_gy) > 3 ||
            abs_i32(gz_dps - last_gz) > 3;

        if (changed) {
            usart1_puts("A=(");
            usart1_puti(ax_mg); usart1_putc(',');
            usart1_puti(ay_mg); usart1_putc(',');
            usart1_puti(az_mg); usart1_puts(")mg G=(");
            usart1_puti(gx_dps); usart1_putc(',');
            usart1_puti(gy_dps); usart1_putc(',');
            usart1_puti(gz_dps); usart1_puts(")dps\r\n");

            render_horizon(ax_mg, ay_mg, az_mg, gx_dps, gy_dps, gz_dps, ok);

            last_ax = ax_mg; last_ay = ay_mg; last_az = az_mg;
            last_gx = gx_dps; last_gy = gy_dps; last_gz = gz_dps;
            first = 0;
        } else {
            delay_cycles(24000u); /* 1.5 ms fast I2C poll cadence while steady */
        }
    }
}

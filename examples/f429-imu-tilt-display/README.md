# STM32F429ZI — 3D MPU-9250 IMU + ST7789 Artificial Horizon

Interactive 6-axis IMU telemetry demo: hardware I²C1 reads live accelerometer and gyroscope data from the virtual **MPU-9250** (`0x68`) and renders an artificial horizon, bubble level, and 6-axis bar meters on a 64×48 **ST7789** SPI1 display.

- **Target**: `stm32f429zi` (Cortex-M4 @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`):
  - `imu` (`mpu9250`, `ad0=false`, I²C `0x68`): `gpiob.8`↔`SCL` (pull-up), `gpiob.9`↔`SDA` (pull-up)
  - `lcd` (`st7789`, `64×48`): `gpiob.4`→`CS`, `gpiob.3`→`SCL`, `gpiob.5`→`SDA`, `gpiod.3`→`DC`, `gpiod.4`→`RES`, `gpiod.5`→`BLK`
  - `ld1` (green): level indicator; `ld2` (blue): X tilt; `ld3` (red): Y tilt or free-fall
  - `USART1`: streams `A=(ax,ay,az)mg G=(gx,gy,gz)dps`

## Build & Run

```sh
make
```

Select **3D IMU + Horizon Display** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, then drag the 3D IMU card or move the Gravity / Linear Accel / Gyro sliders.

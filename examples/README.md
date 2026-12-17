# BoardEcho Examples Gallery

Complete, self-contained firmware + Workbench circuit examples covering **STM32F429ZI**, **STM32U585CI**, **ESP32-S3 (ROM-free RAM ELF)**, **FreeRTOS V11.3.1 (MIT)**, **3D MPU-9250 IMU**, **ST7789 TFT**, **WS2812B 8×8 Matrix**, **GPDMA1**, **White-Box Diagnostics**, and **Chip Pack / WASI Part Plugin extensions**.

Every example directory includes:
- Complete compilable source code (`main.c`) & `Makefile`
- Ready-to-import Workbench circuit (`circuit.json`) and project manifest (`boardecho.json`)
- `README.md` listing the required cross-compiler toolchain, wiring, and interactive controls

## Example Matrix

| Directory | Target | Required Toolchain | Highlights | Built-in Demo |
| --- | --- | --- | --- | --- |
| `f429-button-led-uart` | `stm32f429zi` | `arm-none-eabi-gcc` | Starter GPIO button/LED + USART1 | Yes |
| `f429-noop` | `stm32f429zi` | `arm-none-eabi-gcc` | Negative control (`nop` loop) | Yes |
| `f429-st7789-dashboard` | `stm32f429zi` | `arm-none-eabi-gcc` | SPI1 96×64 ST7789 telemetry dashboard + `SW1` / `B1` | Yes |
| [f429-snake](f429-snake/) | `stm32f429zi` | `arm-none-eabi-gcc` | Snake on a 96×76 SPI display, GPIO buttons, keyboard and gamepad | Yes |
| `f429-ws2812-matrix` | `stm32f429zi` | `arm-none-eabi-gcc` | Cycle-exact 16 MHz Thumb asm 8×8 WS2812B matrix (`0` timing errors) | Yes |
| `f429-imu-tilt-display` | `stm32f429zi` | `arm-none-eabi-gcc` | **3D MPU-9250 IMU** (I²C1) + ST7789 artificial horizon & 6-axis bars | Yes |
| `f429-freertos-multitask` | `stm32f429zi` | `arm-none-eabi-gcc` | **FreeRTOS V11.3.1 (MIT)** 3-task static scheduler + queue + ST7789 + UART | Yes |
| `f429-diagnostics-lab` | `stm32f429zi` | `arm-none-eabi-gcc` | Interactive 4-state GPIO contention + Cortex-M4F FPU `0/0` NaN lab | Yes |
| `u585-button-led-uart` | `stm32u585ci` | `arm-none-eabi-gcc` | Cortex-M33 starter KEY/LED + USART1 | Yes |
| `u585-st7789-spi-dma` | `stm32u585ci` | `arm-none-eabi-gcc` | Real **SPI1 v2 + GPDMA1 Ch0** scanline framebuffer streaming to ST7789 | Yes |
| `esp32s3-ram-gpio-uart` | `esp32s3` | `xtensa-esp32s3-elf-gcc` | ROM-free `ram_elf` GPIO button/switch/LEDs + USB-Serial/JTAG console | Yes |
| `esp32s3-ram-st7789-bars` | `esp32s3` | `xtensa-esp32s3-elf-gcc` | ROM-free `ram_elf` GPSPI2 64-byte FIFO → 64×48 ST7789 color bars | Yes |
| [esp32s3-ram-heartbeat](esp32s3-ram-heartbeat/) | `esp32s3` | `xtensa-esp32s3-elf-gcc` | Long-run heartbeat, button sampling, USB uptime and watchdog service | Yes |
| `extensions-pulse-counter` | `stm32f407vg` | `arm-none-eabi-gcc` (+ optional `clang` wasm32) | Custom `.chip.toml` pack + `.part.wasm` C99 plugin + pulse firmware | Import pack |

## Building All Examples

```sh
./examples/build-all.sh
```

Override cross-compilers if they are not on `PATH`:

```sh
ARM_GCC=/path/to/arm-none-eabi-gcc \
XTENSA_S3_GCC=/path/to/xtensa-esp32s3-elf-gcc \
./examples/build-all.sh
```

Running `build-all.sh` builds all 14 ELF binaries and syncs the 13 built-in demo ELFs and auto-wired `circuit.json` manifests into `packages/web-app/public/samples/`.

## Licensing

Original example sources and circuits are licensed under Apache-2.0 unless separately marked. For instance, `f429-snake/main.c` retains its Apache-2.0 OR MIT choice. Third-party kernel code (`f429-freertos-multitask/freertos`, FreeRTOS Kernel V11.3.1, MIT) is documented in `THIRD_PARTY_NOTICES.md`. No proprietary vendor HAL blobs or Espressif ROM binaries are included.

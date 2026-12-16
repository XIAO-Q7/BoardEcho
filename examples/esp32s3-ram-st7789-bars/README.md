# ESP32-S3 — RAM-ELF Hardware SPI2 → ST7789 Color Bars

ROM-free Xtensa LX7 display demo streaming animated 64×48 RGB565 color bars and gradients over ESP32-S3 **GPSPI2** (64-byte hardware FIFO, 32 pixels per transaction) to a virtual **ST7789** TFT display.

- **Target**: `esp32s3` (Xtensa LX7, `ram_elf`)
- **Required Toolchain**: `xtensa-esp32s3-elf-gcc` (Espressif Xtensa GCC)
- **Wiring** (`circuit.json`):
  - `lcd` (`st7789`, `64×48`): `gpio.10`→`CS`, `gpio.12`→`SCL`, `gpio.11`→`SDA`, `gpio.4`→`DC`, `gpio.5`→`RES`, `gpio.6`→`BLK`
  - `btn` (`button`, active-low, pull-up) → `gpio.0`: holds switches to animated RGB gradient
  - `led1` (`led`, green) ← `gpio.2`: toggles once per rendered frame
  - USB-Serial/JTAG (`0x6003_8000`): logs frame counter and display mode

## Build & Run

```sh
make
```

Select **ESP32-S3** → **RAM-ELF SPI2 → ST7789 Bars** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, and hold **BTN**.

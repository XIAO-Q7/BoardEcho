# ESP32-S3 — RAM-ELF GPIO & USB-Serial/JTAG Console

ROM-free bare-metal Xtensa LX7 example running directly from ESP32-S3 IRAM/DRAM (`ram_elf` boot mode — no proprietary Espressif boot ROM required).

- **Target**: `esp32s3` (Xtensa LX7, `ram_elf`)
- **Required Toolchain**: `xtensa-esp32s3-elf-gcc` (Espressif Xtensa GCC)
- **Wiring** (`circuit.json`):
  - `btn` (`button`, active-low, pull-up) → `gpio.0`
  - `sw1` (`switch`, pull-down) → `gpio.4`
  - `led1` (`led`, green) ← `gpio.2` (lights solid when `btn` held, blinks when idle)
  - `led2` (`led`, cyan) ← `gpio.5` (mirrors `sw1`)
  - USB-Serial/JTAG (`0x6003_8000`) streams status lines to the Workbench UART tab

## Build & Run

```sh
make
```

Select **ESP32-S3** → **RAM-ELF GPIO & Console** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, toggle **SW1**, and hold **BTN**.

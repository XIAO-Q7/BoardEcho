# STM32F429ZI — ST7789 Color Telemetry Dashboard

Hardware SPI1 color dashboard rendering live 96×64 RGB565 telemetry bars and waveform/rainbow modes onto a virtual ST7789 display.

- **Target**: `stm32f429zi` (Cortex-M4 @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`):
  - `lcd` (`st7789`, `96×64`): `gpiob.4`→`CS`, `gpiob.3`→`SCL`, `gpiob.5`→`SDA`, `gpiod.3`→`DC`, `gpiod.4`→`RES`, `gpiod.5`→`BLK` (avoids `gpioa.7` used by onboard Ethernet PHY)
  - `sw1` (`switch`, pull-down) → `gpiod.0`: toggles scope vs. rainbow palette
  - `b1` (onboard button, `gpioc.13`): activates alert boost banner + `ld3`
  - `USART1`: prints frame counter and mode transitions

## Build & Run

```sh
make
```

Select **ST7789 Dashboard** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, toggle **SW1**, and hold **B1**.

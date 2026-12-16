# STM32U585CI — SPI1 v2 + GPDMA1 Ch0 ST7789 Scanline Streamer

Real Cortex-M33 peripheral-paced DMA showcase: **GPDMA1 Channel 0** (`REQSEL=7`, `SPI1_TX`) streams RGB565 scanlines directly into **SPI1 v2** (`TXDR8`) to render an animated 96×64 ST7789 display.

- **Target**: `stm32u585ci` (Cortex-M33 @ 4 MHz MSIS)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`):
  - `lcd` (`st7789`, `96×64`): `gpioa.4`→`CS`, `gpioa.5`→`SCL` (AF5), `gpioa.7`→`SDA` (AF5), `gpiob.0`→`DC`, `gpiob.1`→`RES`, `gpiob.2`→`BLK`
  - `key` (`gpioa.0`, active-low): switches between plasma gradient and DMA checkerboard
  - `led` (`gpioc.13`, active-low): toggles on every completed DMA frame
  - `USART1`: prints frame index and transferred byte count

## Build & Run

```sh
make
```

Select **STM32U585CI** → **ST7789 SPI1+GPDMA1** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, and hold **KEY**.

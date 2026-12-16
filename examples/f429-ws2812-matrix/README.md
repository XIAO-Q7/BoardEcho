# STM32F429ZI — WS2812B 8×8 RGB LED Matrix

Cycle-exact WS2812B 8×8 RGB matrix animator written in bare-metal C + Thumb inline assembly for the 16 MHz HSI clock (`T0H = 375 ns`, `T1H = 812.5 ns`, `period = 1250 ns`, zero `bad_timing` warnings).

- **Target**: `stm32f429zi` (Cortex-M4 @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`):
  - `matrix` (`ws2812`, `count=64`, `cols=8`, `grb`): `gpiod.2` → `matrix.DIN`
  - `sw1` (`switch`, pull-down) → `gpiod.0`: toggles Rainbow Plasma vs. Diamond Wave
  - `b1` (`gpioc.13`): triggers gold/white ripple burst
  - `USART1`: logs frame count and pattern mode

## Build & Run

```sh
make
```

Select **WS2812B 8×8 Matrix** in BoardEcho Workbench (auto-wires `circuit.json`) and click **Run**.

# STM32U585CI — Button / LED / UART Starter

Minimal bare-metal Cortex-M33 starter for the STM32U585CI reference board.

- **Target**: `stm32u585ci` (Cortex-M33 @ 4 MHz MSIS)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`, reference board):
  - `gpioa.0` ← `key` (Active-low button with pull-up)
  - `gpioc.13` → `led` (Active-low LED)
  - `USART1` — emits `'U'` at boot

## Build & Run

```sh
make
```

Load `u585-button-led-uart.elf` in BoardEcho Workbench, click **Run**, then hold **KEY** to light the onboard LED.

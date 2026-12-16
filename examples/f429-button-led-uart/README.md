# STM32F429ZI — Button / LED / UART Starter

Minimal bare-metal starter for the STM32F429ZI Nucleo reference board.

- **Target**: `stm32f429zi` (Cortex-M4 @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`, reference board):
  - `gpioc.13` ← `b1` (User button)
  - `gpiob.0` → `ld1` (Green LED)
  - `gpiod.0` / `gpiod.1` — optional external switch/LED mirror
  - `USART1` — emits `'F'` at boot

## Build & Run

```sh
make
```

Load `f429-button-led-uart.elf` in BoardEcho Workbench (or choose **Button / LED / UART** under Built-in demo), click **Run**, then hold **B1** to light **LD1**.

# STM32F429ZI — White-Box Diagnostics Lab

Interactive lab showcasing BoardEcho's white-box electrical & CPU diagnostics without modifying firmware or adding simulator hooks.

- **Target**: `stm32f429zi` (Cortex-M4F @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Wiring** (`circuit.json`):
  - `bus_drv` (`switch`, initially ON) → `gpiod.4`: external strong-HIGH bus driver
  - `sw1` (`switch`, pull-down) → `gpiod.0`: makes firmware drive `gpiod.4` push-pull LOW against `bus_drv` HIGH (4-state contention)
  - `aux` (`led`, orange) → `gpiod.1`: contention indicator
  - `b1` (`gpioc.13`): triggers hardware FPU `0.0f / 0.0f` invalid-operation (`NaN`, `FPSCR.IOC`)
  - `USART1`: send `c` (toggle contention), `f` (trigger FPU NaN), or `h` (status/help)

## Build & Run

```sh
make
```

Select **White-Box Diagnostics Lab** in BoardEcho Workbench, click **Run**, toggle **SW1**, and inspect the **Diagnostics** dock tab.

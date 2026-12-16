# STM32F429ZI — No-op Negative Control

Minimal negative-control firmware that spins on `nop` without touching any peripheral. Useful for confirming that holding **B1** does not falsely drive **LD1** when firmware ignores the pin.

- **Target**: `stm32f429zi`
- **Required Toolchain**: `arm-none-eabi-gcc`

## Build

```sh
make
```

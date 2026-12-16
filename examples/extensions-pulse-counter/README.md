# Ecosystem Extension — STM32F407VG Chip Pack + WASI Pulse Counter Plugin

End-to-end example showing how to combine a custom **Chip Pack** (`stm32f407vg.chip.toml`), a third-party **WASI Part Plugin** (`pulse_counter.part.wasm`, with full C99 source in `plugin/`), and bare-metal ARM firmware without recompiling BoardEcho.

- **Target**: `stm32f407vg` (via `stm32f407vg.chip.toml`)
- **Required Toolchains**:
  - Firmware: `arm-none-eabi-gcc` (ARM GNU Toolchain)
  - Plugin rebuild (optional; prebuilt `pulse_counter.part.wasm` included): `clang --target=wasm32-unknown-unknown` (`plugin/build.sh`)
- **Wiring** (`circuit.json`):
  - `gpiod.0` → `pc0.IN` (periodic rising pulses)
  - `gpiod.1` ← `pc0.ALARM` (mirrors alarm to Discovery red `LD5` on `gpiod.14`)
  - `gpiod.2` → `pc0.RST` (asserted while holding Discovery `B1` on `gpioa.0`)
  - `USART2`: prints pulse count and alarm state

## Usage in BoardEcho Workbench

1. Click **`+ .chip.toml`** and import `stm32f407vg.chip.toml`.
2. In the Circuit Canvas toolbar, click **`+ .part.wasm`** and import `pulse_counter.part.wasm`.
3. Click **Import circuit** and select `circuit.json`, then click **Save circuit**.
4. Build firmware (`make`) and click **Open local firmware** → `extensions-pulse-counter.elf`, then click **Run** (select `usart2` in the UART tab).

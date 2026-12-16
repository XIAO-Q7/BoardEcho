# STM32F429ZI — FreeRTOS V11.3.1 (MIT) 3-Task Multitasking Demo

Real preemptive **FreeRTOS Kernel V11.3.1** (MIT license, zero dynamic heap) running three static tasks with SysTick + PendSV + SVCall context switching, inter-task queue messaging, live 64×48 ST7789 activity monitor, and USART1 console.

- **Target**: `stm32f429zi` (Cortex-M4F @ 16 MHz HSI)
- **Required Toolchain**: `arm-none-eabi-gcc` (ARM GNU Toolchain)
- **Third-Party License**: FreeRTOS Kernel V11.3.1 — MIT License (see `freertos/LICENSE.md` and `../THIRD_PARTY_NOTICES.md`)
- **Tasks**:
  - `led_task`: toggles `LD1`, mirrors `B1`→`LD3`, publishes heartbeat struct to FreeRTOS queue
  - `display_task`: blocks on queue and renders live 3-task bar monitor on `lcd` (`st7789`, `64×48`)
  - `console_task`: prints `[FreeRTOS] tick=...` telemetry and handles UART commands (`b` toggles `LD2`)

## Build & Run

```sh
make
```

Select **FreeRTOS 3-Task Demo** in BoardEcho Workbench (auto-wires `circuit.json`), click **Run**, hold **B1**, or send `b` over UART.

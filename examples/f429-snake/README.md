# Snake · Orchard Run (STM32F429ZI)

Choose **NUCLEO-F429ZI → Built-in demo → Snake · ST7789 + Gamepad**. The Gamepad tab opens under the circuit. Click **Run at 1×**, wait for **READY**, then press **Space** or **Play / Pause**. The player does not move until you start the round.

- Use the arrow keys, WASD, or the directional pad to steer. The first apple is straight ahead. The **P** counter is your score and **B** is your best score since MCU reset. Each apple adds a segment and speeds up subsequent steps, down to a 130 ms interval.
- Space pauses/resumes the round. A wall or self collision shows **OVER**; filling the field shows **WIN**. Space starts a new round. The workbench's top-level Pause/Continue instead controls the entire CPU.
- The Gamepad mirrors the actual ST7789 frame. It sends `w`, `d`, `s`, `a`, `p` to USART1; it does not implement any game rules. Leave the Gamepad tab active for keyboard input. Play switches **Max** to **1×** for human input. You can also enter a single command at a time in the UART terminal.
- The five canvas buttons work independently of the plugin. Hold a button for at least one 5 ms sampling interval and release it before pressing it again. Use **1×** speed to play.

## Hardware

The circuit uses the bare MCU without the reference board. All button inputs are active high.

| Device | MCU pins |
| --- | --- |
| Up / right / down / left / play | PC0 / PC1 / PC2 / PC3 / PC4 |
| ST7789, 96×76 RGB565 | PB3 SCK, PB5 MOSI, PB4 CS, PD3 DC, PD4 RES, PD5 BLK |

SysTick wakes the MCU every 5 ms at 16 MHz. Once initialized, the firmware updates tiles instead of streaming the entire screen every frame. To inspect a move, start the logic analyzer **after** the initial drawing and select PB3, PB5, PB4 in that order for SPI mode 0.

## Rebuild

From this directory run `make` with `arm-none-eabi-gcc` on PATH. The startup, register helpers and linker script are in `../common/`. Use this directory as a local Bridge workspace, or copy the ELF and circuit into `packages/web-app/public/samples/` as `f429-snake.elf` and `f429-snake.circuit.json` respectively. The repository build-all script also performs this sync. The built-in demo ships both files and requires no cross-compiler to play.

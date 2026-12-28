# BoardEcho

[简体中文](README.md) · [Try it online](https://boardecho.pages.dev/lab/) · [Download v0.0.1](https://boardecho.pages.dev/en/community#downloads) · [GitHub Releases](https://github.com/XIAO-Q7/BoardEcho/releases/latest) · [Manual](https://boardecho.pages.dev/en/start) · [Apache-2.0](LICENSE)

**Real Firmware. Virtual Hardware.**

BoardEcho is an open-source embedded simulator. While you wait for a board, run firmware compiled for the chip, wire up a virtual sensor and display, and inspect what your driver reads and writes. The web workbench runs locally in your browser. You don't need an account, and your firmware stays on your machine.

[![BoardEcho workbench showing an STM32F429ZI reading a tilted MPU-9250 and drawing an artificial horizon on an ST7789 display](docs/images/imu-en.png)](https://boardecho.pages.dev/lab/?demo=f429-imu-tilt-display)

**Try the [artificial horizon](https://boardecho.pages.dev/lab/?demo=f429-imu-tilt-display)**. Click **Run** and drag the 3D model on the MPU-9250 card. The STM32F429ZI firmware reads the sensor over I²C and draws the horizon on the ST7789 over SPI. Open the UART panel to see the acceleration and angular velocity readings. [Source and wiring](examples/f429-imu-tilt-display/)

## What can I do with it?

| Question | Try it in the workbench |
| --- | --- |
| Is the driver sending data to the display? | Run the [U585 display demo](https://boardecho.pages.dev/lab/?demo=u585-st7789-spi-dma). Hold **KEY** to switch from a gradient to a checkerboard. Inspect SPI traffic with the [logic analyzer](https://boardecho.pages.dev/en/signals). |
| What happens when two outputs drive the same line? | Run the [F429 diagnostics lab](https://boardecho.pages.dev/lab/?demo=f429-diagnostics-lab), toggle **SW1** and look for contention on PD4 under **Diagnostics**. Try this only in simulation. |
| How can someone else replay my inputs? | Pause an STM32 experiment. Select **Export experiment** → **Include input recording**. Save the wiring and inputs in a `.tb.json` file and [replay them](https://boardecho.pages.dev/en/storage) with the same firmware and engine version. |
| Did my driver change break an existing test? | Rerun inputs and assertions with the [CLI](docs/automation.md), or connect your AI assistant to the [local MCP server](docs/mcp.md) to run authorized experiments and inspect results. |

For a playable example, open [Snake](https://boardecho.pages.dev/lab/?demo=f429-snake) and run at 1×. Keep the **Gamepad** tab active, wait for **READY**, then press **Space** and steer with the arrow keys. The [game logic](examples/f429-snake/main.c) runs on the virtual STM32. The gamepad sends commands and mirrors the display.

## First experiment

Open the [F429 lab](https://boardecho.pages.dev/lab/?demo=f429-button-led-uart), choose English and select **Run + capture**. Hold B, release it, then pause. PC13 is the input. The firmware reads it and changes PB0. Try [the no-op image](https://boardecho.pages.dev/lab/?demo=f429-noop) with the same wiring. PC13 moves, but PB0 remains undriven.

**Scope:** v0.0.1 simulates one board at a time and includes 13 examples for STM32F429ZI, STM32U585CI and ESP32-S3. Check the [support matrix and test results](https://boardecho.pages.dev/en/matrix) before loading your own firmware. Select the board, wire the parts to the pins your program uses and load the original ELF. STM32 also accepts HEX and BIN with a load address. The ESP32-S3 examples start from RAM. To boot from Flash, supply a matching ROM and a complete Flash image. Use physical hardware to verify electrical behaviour, power consumption and precise timing.

## Pick a build

[BoardEcho v0.0.1](https://github.com/XIAO-Q7/BoardEcho/releases/tag/v0.0.1) includes portable builds, a standalone Web archive, a VS Code extension, SDKs and examples. [Choose a download](https://boardecho.pages.dev/en/community#downloads) · [Setup and self-hosting](https://boardecho.pages.dev/en/install) · [Changelog](CHANGELOG.md)

- [Online workbench](https://boardecho.pages.dev/lab/): run in your browser with WASM. To self-host, serve the extracted Web archive over HTTPS or localhost, not `file://`.
- Portable: run `BoardEcho.cmd` on Windows x64 or `./BoardEcho` on Linux x64/ARM64 or Apple silicon. Open the local URL printed in the terminal; don't share it. Each archive includes the web UI, Node.js, native and WASM engines, CLI and MCP. No separate Web download is needed. Press Ctrl+C to stop. Builds are unsigned.
- VS Code: install the VSIX locally in a trusted workspace. [Workspace setup](https://boardecho.pages.dev/en/workspace).
- [Part SDK](https://boardecho.pages.dev/en/parts) and [Tool SDK](https://boardecho.pages.dev/en/tools): device models and panels. Only run trusted plugins. Local JS runs in the page without a sandbox.

## Build and test

On Linux install Git, Python 3.11+, Node.js 24, npm, stable Rust, make, C/C++, Clang/llvm-ar, WASI headers, wasm-ld, Arm GNU embedded tools and `xtensa-esp32s3-elf-gcc`. Run in the checkout root:

```sh
rustup target add wasm32-wasip1
npm ci --include=dev
npm run bootstrap
npm run build:site
npm run preview:site
```

Open `http://127.0.0.1:4177/`. The public site is `dist/site/`; the standalone workbench is `packages/web-app/dist/`. For development use `npm run dev`.

On Linux x64, install Chromium with `node node_modules/playwright-core/cli.js install chromium --only-shell` or set `CHROMIUM_PATH`. Run `npm run ci:local` to install locked dependencies and run `npm run verify`. From a clean checkout, `npm run ci:local -- --package` also builds and tests local preview archives. Only official release tags trigger the four-platform GitHub Actions build. See the [release procedure](docs/releasing.md), [CLI guide](https://boardecho.pages.dev/en/cli) and [MCP guide](https://boardecho.pages.dev/en/mcp).

## Feedback and rights

Sign in to GitHub to [report a bug or request a feature](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose), or join QQ group **1139768563**. Include the version, target, wiring, input sequence and expected versus actual behaviour. Do not attach private firmware, Flash dumps, credentials or local bridge URLs. Contributors retain copyright and sign off under DCO 1.1. See [contributing](CONTRIBUTING.md) and [brand use](LICENSING.md#brand-use).

Original software and code snippets are under [Apache-2.0](LICENSE). Original articles, manual text and instructional diagrams are under [CC BY 4.0](LICENSE-DOCS.txt). This does not relicense separately licensed files, third-party works or branding. See [scope and attribution](LICENSING.md), [notices](NOTICE) and [sample attributions](examples/THIRD_PARTY_NOTICES.md).

# BoardEcho

[简体中文](README.md) · [Workbench](https://boardecho.pages.dev/lab/) · [Manual](https://boardecho.pages.dev/en/start) · [Boards and test results](https://boardecho.pages.dev/en/matrix) · [Downloads & feedback](https://boardecho.pages.dev/en/community)

Run firmware built for a supported microcontroller and inspect the signals it produces. The web build runs on your machine. Start without an account, a toolchain or a physical board.

## First experiment

Open the [F429 lab](https://boardecho.pages.dev/lab/?demo=f429-button-led-uart), choose English and select **Run + capture**. Hold B, release it, then pause. PC13 is the input. The firmware reads it and changes PB0. Try [the no-op image](https://boardecho.pages.dev/lab/?demo=f429-noop) with the same wiring. PC13 moves, but PB0 remains undriven.

For your own program, select the exact board in **All controls**, map the parts to the pins the program uses and load the original ELF. STM32 also accepts HEX and addressed BIN. ESP32-S3 RAM samples don't require a ROM; Flash boot needs a matching user-supplied ROM and image. No complete chip family, electrical accuracy, wireless stack or cycle-exact timing is implied.

## Pick a build

- [Online simulator](https://boardecho.pages.dev/en/): WASM. For self-hosting serve the extracted Web archive over HTTPS or localhost, not `file://`.
- Portable: Windows x64 (`BoardEcho.cmd`), Linux x64/ARM64 or Apple silicon (`./BoardEcho`). Open the loopback URL printed in the terminal; don't share it. Includes Node, native and WASM engines, CLI and MCP. Stops on Ctrl+C. Builds are unsigned.
- VS Code: install the VSIX locally in a trusted workspace. [Workspace setup](https://boardecho.pages.dev/en/workspace).
- [Part SDK](https://boardecho.pages.dev/en/parts) and [Tool SDK](https://boardecho.pages.dev/en/tools): device models and panels. Only run trusted plugins. Local JS runs in the page without a sandbox.

Public preview. No public installer is implied by a successful CI build. See the [changelog](CHANGELOG.md) and [release procedure](docs/releasing.md).

## Build and test

On Linux install Git, Python 3.11+, Node.js 24, npm, stable Rust, make, C/C++, Clang/llvm-ar, WASI headers, wasm-ld, Arm GNU embedded tools and `xtensa-esp32s3-elf-gcc`. Run in the checkout root:

```sh
rustup target add wasm32-wasip1
npm ci --include=dev
npm run bootstrap
npm run build:site
npm run preview:site
```

Open `http://127.0.0.1:4177/`. The public site is `dist/site/`; the standalone workbench is `packages/web-app/dist/`. For development use `npm run dev`. Install Chromium with `node node_modules/playwright-core/cli.js install chromium --only-shell` or set `CHROMIUM_PATH`, then use `npm run verify` in a clean checkout. [CLI tests](https://boardecho.pages.dev/en/cli) · [MCP](https://boardecho.pages.dev/en/mcp).

## Feedback and rights

QQ group **1139768563**. Include version, target, wiring, input sequence and expected vs actual behaviour. Do not attach sensitive data. Contributors retain copyright and sign off under DCO 1.1. See [contributing](CONTRIBUTING.md) and [brand use](LICENSING.md#brand-use).

Original software and code snippets are under [Apache-2.0](LICENSE). Original articles, manual text and instructional diagrams are under [CC BY 4.0](LICENSE-DOCS.txt). This does not relicense separately licensed files, third-party works or branding. See [scope and attribution](LICENSING.md), [notices](NOTICE) and [sample attributions](examples/THIRD_PARTY_NOTICES.md).

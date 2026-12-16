# BoardEcho

**Real Firmware. Virtual Hardware.** 真实固件，虚拟硬件。

BoardEcho 是嵌入式仿真工作台。加载固件，在画布操作按钮、查看串口和信号，再把实验录制下来重放。当前是私有开发版本，不是公开发行包。支持范围取决于具体芯片、指令、外设及接线；运行示例不代表完整硬件认证。

## 从源码启动

在 Linux 安装 Git、Python 3.11+、Node.js 24、npm、稳定版 Rust、C/C++ 构建工具和 make。需要 clang/llvm-ar、wasi-libc 头文件、wasm-ld（或 Zig），以及 PATH 中的 `arm-none-eabi-gcc`、`arm-none-eabi-objcopy` 和 `xtensa-esp32s3-elf-gcc`。可用 `WASI_INCLUDE_DIR`、`CC_wasm32_wasip1`、`AR_wasm32_wasip1`、`CLANG` 和 `WASM_LD` 覆盖工具位置。首次准备需要联网，后续可复用已经校验的上游对象。

```sh
rustup target add wasm32-wasip1
npm ci --include=dev
npm run bootstrap
npm run dev
```

在终端给出的本地地址打开 **First lab**，运行后按住 B1 或键盘 B，松开。观察 PC13 输入和 PB0 输出，以及 LD1 的变化。切换 **Try no-op**，相同操作应只留下输入。静态构建在 `packages/web-app/dist`，通过 HTTP 提供，无需在线仿真服务。

`bootstrap` 依次校验并准备固定版本的第三方源码、编译 WASI、从源码生成演示和器件资源、构建前端。修改 Rust 后执行 `npm run kernel`；修改示例固件或器件后执行 `npm run assets`。生成物不纳入版本控制。ESP32-S3 RAM 示例与带 ROM 的完整启动不是同一条件。

## 结构与验证

- `crates/sim-probe`：时钟、CPU、片内外设、接线、板外器件和会话；`crates/boardecho-runtime`：WASI 和可选原生单板执行器。
- `packages`：协议、单板 Web、工作台组件、本地桥和 VS Code 扩展。`part-sdk`：板外器件；`examples`：固件和电路。已有工程及录制文件沿用原有协议标识。
- [自动化](docs/automation.md) · [MCP](docs/mcp.md) · [工具插件](docs/tool-plugins.md) · [器件 SDK](part-sdk/README.md) · [示例](examples/README.md)

从干净检出执行 `npm ci --include=dev` 后，运行 `npm run verify` 可一键重建并验证单板产品。需要 Chromium（`CHROMIUM_PATH` 指向浏览器，或用 `node node_modules/playwright-core/cli.js install chromium --only-shell` 安装）。面向 main 的 PR 与手动工作流使用同一入口，不部署、不发布。也可在完成 bootstrap 后分项运行：

```sh
cargo test --locked --release --workspace --all-features
npm test
npm run test:browser  # 需要 Chromium，必要时指定 CHROMIUM_PATH
cargo build --locked --release -p boardecho-runtime --features native-host --bin boardecho-board
BOARDECHO_BOARD_BIN="${CARGO_TARGET_DIR:-$PWD/target}/release/boardecho-board" npm run test:native
```

## 运行方式与工程兼容

浏览器及扩展使用 WASM；在本地桥启动时指定 `--board-bin` 或 `BOARDECHO_BOARD_BIN` 选择原生单板，`--wasm` 可明确使用便携引擎。`describe({catalog:true}).features.jit` 表示该引擎支持 JIT，不代表已经编译、命中或提速。单步、冷代码和部分调试路径可使用解释器；启动编译本身也有开销。WASM 仍支持批执行和轮询快进。

新工程使用 `boardecho.json`、`boardecho.circuit.json` 和 `.boardecho/layout.json`。旧工程沿用原文件名读写；同一目录有两份配置时优先 BoardEcho。已有实验、Flash、录制、存储键及插件标识保持兼容。VS Code 新命令和设置以 `boardecho.` 开头，未显式配置时仍读取原有设置。MCP 工具使用 `boardecho_` 前缀。

## 试用包和发行

`main` 验证通过后会保留试用包。手动选择全平台演练时，需各目标在本机运行并通过解压检查。普通提交不创建标签或正式发行。版本 PR 和 Tag 的使用方法见 [发行说明](docs/releasing.md)，原生包启动方法见 [便携版](docs/portable.md)。

## 贡献和许可

通用功能在这个仓库修改。提交变更请给出最小可复现实验、期望结果及相同输入下的前后对照，勿提交本地工具、固件镜像、构建缓存或无权分发的第三方内容。引擎原有 Apache-2.0 声明见 [LICENSE.engine](LICENSE.engine) 和 [NOTICE](NOTICE)。其他部分保留各自的声明，见 [第三方说明](examples/THIRD_PARTY_NOTICES.md)。尚未确定整仓的对外许可或开放贡献条款。

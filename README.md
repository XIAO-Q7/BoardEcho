# BoardEcho

[English](README.en.md) · [在线体验](https://boardecho.pages.dev/lab/) · [下载 v0.0.1](https://boardecho.pages.dev/zh/community#downloads) · [GitHub Releases](https://github.com/XIAO-Q7/BoardEcho/releases/latest) · [使用手册](https://boardecho.pages.dev/zh/start) · [Apache-2.0](LICENSE)

**Real Firmware. Virtual Hardware.** 真实固件，虚拟硬件。

BoardEcho 是一个开源的嵌入式仿真平台。板子还没到手，你也能在虚拟电路上运行给真实芯片编译的固件，接上传感器和屏幕，看看驱动读到了什么、又发出了什么。网页版在本机运行，无需注册，也不会把你打开的固件上传到服务器。

[![BoardEcho 工作台：STM32F429ZI 读取倾斜的 MPU-9250，在 ST7789 彩屏上绘出地平线](docs/images/imu-zh.png)](https://boardecho.pages.dev/lab/?demo=f429-imu-tilt-display)

**试试图中的[姿态仪](https://boardecho.pages.dev/lab/?demo=f429-imu-tilt-display)**：点「运行」，拖动 MPU-9250 卡片上的三维模型。STM32F429ZI 固件通过 I²C 读取传感器，再通过 SPI 把倾斜的地平线画到 ST7789 上。打开串口面板，还能看到固件读到的加速度和角速度。[查看示例源码和接线](examples/f429-imu-tilt-display/)

## 可以用它做什么？

| 想解决的问题 | 在工作台里试一试 |
| --- | --- |
| 屏幕没按预期刷新，数据发出去了吗？ | 运行 [U585 刷屏实验](https://boardecho.pages.dev/lab/?demo=u585-st7789-spi-dma)，按住 KEY，观察渐变图案变成棋盘格，再用[逻辑分析仪](https://boardecho.pages.dev/zh/signals)看 SPI 波形。 |
| 两个输出把同一根线拉向相反的电平，会怎样？ | 运行 [F429 诊断实验](https://boardecho.pages.dev/lab/?demo=f429-diagnostics-lab)，拨动 SW1，在「诊断」里查看 PD4 的冲突。只在仿真中尝试。 |
| 怎么让同事按同样的时序复现问题？ | 在 STM32 实验中暂停，点「导出实验工程」，勾选「包含输入记录」。把接线和操作保存为 `.tb.json`，用同版内核和同一份固件[重新运行](https://boardecho.pages.dev/zh/storage)。 |
| 改完驱动，怎样再跑一遍测试？ | 用 [CLI](docs/automation.md) 跑输入和断言，或通过[本地 MCP 服务](docs/mcp.md)让自己选择的 AI 助手运行已授权的实验、读取结果。 |

也可以玩一局[贪吃蛇](https://boardecho.pages.dev/lab/?demo=f429-snake)：用 1× 速度运行，保持「手柄」面板打开，等屏幕显示 **READY** 后按空格开始，用方向键转弯。[游戏逻辑](examples/f429-snake/main.c)运行在虚拟 STM32 上，手柄只负责发送操作和显示画面。

## 从按键开始

打开[按键点灯实验](https://boardecho.pages.dev/lab/?demo=f429-button-led-uart)，点「运行并采集」，按住键盘上的 **B** 再松开。暂停后看两条线：PC13 是输入，固件读到它后才会改变 PB0。换成[空循环](https://boardecho.pages.dev/lab/?demo=f429-noop)，输入照常变化，PB0 却保持悬空，灯也不会亮。

## 下载与运行

[v0.0.1 正式版](https://github.com/XIAO-Q7/BoardEcho/releases/tag/v0.0.1) 提供四个平台的便携包、独立 Web 包、VS Code 扩展、SDK 和示例。[按系统选包](https://boardecho.pages.dev/zh/community#downloads) · [安装与自行部署](https://boardecho.pages.dev/zh/install) · [更新日志](CHANGELOG.md)

| 入口 | 用途 |
| --- | --- |
| 网页 / Web.zip | 浏览器 WASM；自行部署时用 HTTPS 或 localhost，不能直接双击 HTML |
| 便携包 | Windows x64 运行 `BoardEcho.cmd`，Linux x64/ARM64 和 Apple 芯片 Mac 运行 `./BoardEcho`，再打开终端显示的本机地址。已含网页界面、Node.js、原生引擎、WASM、CLI 和 MCP，无需另下 Web 包 |
| VSIX | 在可信工程里安装本地扩展，打开 BoardEcho 工作台，使用 WASM |
| [器件 SDK](https://boardecho.pages.dev/zh/parts) / [工具 SDK](https://boardecho.pages.dev/zh/tools) | 编译数字器件或编写工作台面板。JS 插件可访问当前页面，只加载可信代码 |

**支持范围**：v0.0.1 提供单板仿真，内置 13 个示例。STM32F429ZI、STM32U585CI 可加载 ELF、HEX 或指定地址的 BIN。ESP32-S3 内置示例从 RAM 启动；如需从 Flash 启动，须自备匹配的 ROM 和完整 Flash 镜像。加载自己的固件前，先查[板型、外设和测试记录](https://boardecho.pages.dev/zh/matrix)。仿真不能代替实板电气、功耗和精确时序测试。

**反馈**：登录 GitHub 后可[报告问题或提建议](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose)，也欢迎加入 **QQ 群 1139768563**。请附版本、板型、接线、最短复现步骤及预期与实际结果。分享实验前检查是否包含私有固件或 Flash 数据，不要公开密钥或本机服务地址。[反馈与贡献](CONTRIBUTING.md)

## 从源码启动

在 Linux 安装 Git、Python 3.11+、Node.js 24、npm、稳定版 Rust、C/C++ 构建工具和 make。需要 clang/llvm-ar、wasi-libc 头文件、wasm-ld（或 Zig），以及 PATH 中的 `arm-none-eabi-gcc`、`arm-none-eabi-objcopy` 和 `xtensa-esp32s3-elf-gcc`。可用 `WASI_INCLUDE_DIR`、`CC_wasm32_wasip1`、`AR_wasm32_wasip1`、`CLANG` 和 `WASM_LD` 覆盖工具位置。首次准备需要联网，后续可复用已经校验的上游对象。

```sh
rustup target add wasm32-wasip1
npm ci --include=dev
npm run bootstrap
npm run dev
```

在终端给出的本地地址打开「第一课」（First lab），运行后按住 B1 或键盘 B，再松开。观察 PC13 输入和 PB0 输出，以及 LD1 的变化。点「换成空循环」（Try no-op），相同操作应只留下输入。静态构建在 `packages/web-app/dist`，通过 HTTP 提供，无需在线仿真服务。

`bootstrap` 依次校验并准备固定版本的第三方源码、编译 WASI、从源码生成演示和器件资源、构建前端。修改 Rust 后执行 `npm run kernel`；修改示例固件或器件后执行 `npm run assets`。生成物不纳入版本控制。ESP32-S3 RAM 示例与带 ROM 的完整启动不是同一条件。

## 结构与验证

- `crates/sim-probe`：时钟、CPU、片内外设、接线、板外器件和会话；`crates/boardecho-runtime`：WASI 和可选原生单板执行器。
- `packages`：协议、单板 Web、工作台组件、本地桥和 VS Code 扩展。`part-sdk`：板外器件；`examples`：固件和电路。已有工程及录制文件沿用原有协议标识。
- [自动化](docs/automation.md) · [MCP](docs/mcp.md) · [工具插件](docs/tool-plugins.md) · [器件 SDK](part-sdk/README.md) · [示例](examples/README.md)

在 Linux x64 运行 `npm run ci:local` 安装锁定依赖并执行 `npm run verify`，重建并验证单板产品。需要 Chromium（`CHROMIUM_PATH` 指向浏览器，或先运行 `npm ci --include=dev`，再用 `node node_modules/playwright-core/cli.js install chromium --only-shell` 安装）。这是本地命令，不会推送或发布。也可在完成 bootstrap 后分项运行：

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

在干净的 Linux x64 检出上运行 `npm run ci:local -- --package`，可在验证后生成并解压试跑本地预览包。分支推送、PR 和预发布标签不触发 GitHub Actions。只有新建并推送正式版本标签（如 `v0.0.1`）才运行远端四平台构建，全部通过后创建待审核的发行草稿。详见[发行说明](docs/releasing.md)和[便携版](docs/portable.md)。

## 官网和双语手册

完成 `npm run bootstrap` 后，运行 `npm run build:site`，再用 `npm run preview:site` 本地查看。`npm run test:site` 检查点灯演示、手册、语言切换和工作台入口。静态目录是 `dist/site/`，不影响独立工作台包。详见[网站维护说明](website/README.md)。

## 贡献和许可

自有程序和文档中的代码块采用 [Apache-2.0](LICENSE)，原创文章、教程文字及教学示意图采用 [CC BY 4.0](LICENSE-DOCS.txt)。已有单独许可、第三方组件及品牌标识不被重新授权，详见[许可范围](LICENSING.md)、[来源声明](NOTICE)和[示例署名](examples/THIRD_PARTY_NOTICES.md)。

贡献前请先看[贡献指南](CONTRIBUTING.md)，准备最小实验、预期与相同输入下的前后对照。请勿提交构建缓存、私有镜像或无权分发的内容。贡献者保留版权，提交采用 DCO 1.1 签署。独立发行请参阅[品牌使用规则](LICENSING.md#品牌使用)。

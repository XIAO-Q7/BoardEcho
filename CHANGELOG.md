# Changelog

## 0.1.0-beta.1 (2026-12-24)

### 先试一次 / Start here

打开[按键实验](https://boardecho.pages.dev/lab/?demo=f429-button-led-uart)，运行后按住 B 再松开。PC13 先变，固件读到输入后才驱动 PB0。换成空循环再试，输入仍变化，输出保持悬空。无需注册或上传自己的固件。

Run the [button lab](https://boardecho.pages.dev/lab/?demo=f429-button-led-uart), press B and release it. Switch to No-op to see why a changing input alone won’t light the LED.

### 首版内容 / First preview

- 单板仿真：STM32F429ZI、STM32U585CI、ESP32-S3，13 个内置示例。网页使用 WASM，本地便携版另带原生引擎。 / Three built-in targets, 13 examples, browser WASM and a native option in portable builds.
- 中英工作台：切换界面语言，接线、看串口和总线、查寄存器与异常。可保存实验、回放输入、比较用例结果。 / Chinese and English workspace controls, serial and bus traces, fault inspection, saved experiments and replay.
- 用 C 编写数字器件，用 JavaScript 扩展工作台。CLI 和本地 MCP 服务可反复执行指定用例。 / C device models, JavaScript panels, CLI tests and a local MCP server.
- [支持表与测试记录](https://boardecho.pages.dev/zh/matrix) · [Compatibility and results](https://boardecho.pages.dev/en/matrix) · [下载与反馈 / Downloads and feedback](https://boardecho.pages.dev/zh/community) · QQ 群 1139768563。

### 使用前请看 / Known limits

内置示例能运行不等于整个芯片系列可用。S3 示例为 RAM 下载起态，不包含 ROM；F429 缺少完整的外部 SDRAM 路径。新版本请保留原实验环境，不能保证跨版本回放。只加载可信插件，分享前检查固件、Flash 和日志。便携应用未签名或公证。

S3 samples start from RAM. No ROM is bundled. F429 external SDRAM is incomplete. Keep the original build for replay. Use trusted plugins and review logs and Flash before sharing. Portable apps are unsigned and not notarized.


### 新功能

* establish BoardEcho single-board simulator and workbench ([2e37da4](https://github.com/XIAO-Q7/BoardEcho/commit/2e37da4449d6893311624e666acf2e4fee002828))
* integrate the bilingual BoardEcho site, workbench and release catalog ([d6f8372](https://github.com/XIAO-Q7/BoardEcho/commit/d6f8372d63baa656544b7b8bc66776a177e595d9))
* isolate demo circuits, follow system appearance and document part validation ([fef6098](https://github.com/XIAO-Q7/BoardEcho/commit/fef6098bec39748b78bd5cbcae291db234777793))
* **website:** open three built-in labs from the bilingual About page ([0c6646d](https://github.com/XIAO-Q7/BoardEcho/commit/0c6646d76c123d18b93647727d2d6315c835b65e))


### 问题修复

* **build:** avoid unsupported SoftFloat bfloat16 objects in native Clang builds ([8656c73](https://github.com/XIAO-Q7/BoardEcho/commit/8656c730dbdfa0645a523595370f6705d3c0ee44))
* **release:** trim duplicate Arm conversion, ship device credits and pin notice line endings ([9c867fd](https://github.com/XIAO-Q7/BoardEcho/commit/9c867fdc4efee5e78dd464aad97d28e5f978e5b4))
* **windows:** restore ESP32-S3 experiments in the portable WASM runtime ([271e4eb](https://github.com/XIAO-Q7/BoardEcho/commit/271e4ebf9298be117fb712d4e0e85695e91cdf5b))


### 文档

* **website:** record the reverified sample results for the trimmed engine ([06fb2bd](https://github.com/XIAO-Q7/BoardEcho/commit/06fb2bd7d10c1f27ec742561e35c97fb9c09026f))
* **website:** tighten bilingual scenario copy on the About page ([09bbe36](https://github.com/XIAO-Q7/BoardEcho/commit/09bbe36f849285cc23b4fcab49f3686b8bd8ceb8))
* **website:** update bilingual guides, examples and support notes ([edda117](https://github.com/XIAO-Q7/BoardEcho/commit/edda117b05ec7af13d277c080b637a3751f7c9f1))

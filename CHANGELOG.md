# Changelog

## 0.1.0-beta.1 · 待发布 / Unreleased

<!-- first-release -->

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

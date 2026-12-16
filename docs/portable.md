# BoardEcho 本地便携版

解压到可写目录。Windows 运行 `BoardEcho.cmd`，Linux 与 macOS 在解压目录运行 `./BoardEcho`。打开终端显示的本机网址，浏览器需要保持连接。关闭终端或按 Ctrl+C 停止。不要转发带有访问参数的地址。程序未做平台签名或公证，不要绕过操作系统安全策略。

本包包含 Node.js 24、原生单板引擎、便携 WASM 和本地网页，不需要安装编译工具。默认工作目录为 `workspace/`，默认不开 GDB。只打开可信工程。要指定工程请传入 `--workspace` 和**绝对路径**。重新编译自有固件仍需相应交叉编译器。

在解压目录验证：`./bin/node tools/experiment.mjs examples/automation/button.json --firmware packages/web-app/public/samples/f429-button-led-uart.elf --native ./bin/boardecho-board`。Windows 将两个可执行文件分别换成 `bin\node.exe` 和 `bin\boardecho-board.exe`。本地 MCP 入口是 `tools/mcp.mjs`。详见 `docs/automation.md` 和 `docs/mcp.md`。

本包版本与源码提交见 `VERSION`。Node 和第三方声明见包内许可证、`Native-dependencies.txt`、`vendor/kernel/notices` 及 `packages/web-app/dist/notices`。仅限获准使用的测试范围；打包不授予额外再分发许可。

# BoardEcho MCP Server · 本地接入

通过支持 MCP stdio 的客户端运行单板仿真实验，不需要浏览器、端口、服务账号或模型密钥。服务本身不调用大模型，不编译项目，不操作实板。每次运行独立加载原固件，不接管现有工作台。协议范围：MCP `2025-11-25`、`2025-06-18` 的 stdio、生命周期、ping、tools 和请求取消，不包含 HTTP、资源、提示模板或异步任务。

## 第一次使用

1. 使用 Node.js 24。首次从源码运行时，按 [README](../README.md) 准备依赖并执行 `npm run bootstrap`。
2. 在客户端添加一个 **stdio** Server，命令选择 `node`（找不到时选择 Node 的绝对路径），参数只有一个：解压目录下 `tools/mcp.mjs` 的**绝对路径**。不要把整个命令当一个参数，也不要用会在 stdout 打印日志的 npm 包装命令。以 `examples/mcp/client.json` 为通用模板，替换路径后按客户端要求合并，不要覆盖原配置。
3. 核对客户端发现了下方 5 个工具。第一次只使用自带示例，可发出这样的请求：

> 列出 BoardEcho 工程。用默认用例分别运行 wiring 和 noop。分别查两个 runId 的 gpioc.13 和 gpiob.0 事件，说明两者的输入与输出有什么不同，再复跑失败用例。区分实验不通过和工具调用错误，不改判据。

`wiring` 和 `noop` 使用相同接线检查，前者通过，后者预期第 5 步失败。`button` 是带串口与按下/松开时序的完整例子，`u585` 测低电平点灯，`s3` 使用独立接线和 RAM ELF。离线自检可在解压根目录执行 `node tests/test-mcp.mjs`，它会临时启动并退出一个本地实例，不改客户端设置。

## 让客户端使用自己的工程

复制 `examples/mcp/projects.json` 到自己管理的目录，保留希望授权的条目。给 Server 的参数列表追加 `--catalog` 和这份文件的绝对路径（两个独立参数）。清单完全替代默认列表，不递归扫描文件。示例：

```json
{
  "version": 1,
  "projects": [
    {"id":"thermostat", "firmware":"build/app.elf", "case":"checks/boot.json", "circuit":"board/circuit.json", "allowSteps":false}
  ]
}
```

以上是路径占位符，请换成自己的固件和 [Automation v1](automation.md) 用例，**不是工程源码目录**。路径相对于清单目录解析，也可用绝对路径。电路可省略，不能与用例中的 `board` 并用。启动时校验并固定用例、接线与 SHA-256；每次运行前及 CLI 加载时复核固件。重新编译后需重启该客户端的 Server；用例若自行锁定旧哈希，也需有意更新。不要使用不可信清单或将清单交给模型修改。

- `allowSteps` 默认为 `false`，只准执行给定用例。开启后客户端可以替换**整个步骤数组**，不能更换目标、接线、固件或执行程序。`button`、`u585`、`s3` 演示开启；`wiring`、`noop` 固定。开启后可读取仿真内存及 Flash 中的代码与数据，核对隐私边界后再用。
- 默认 WASM。若已有同版原生程序，由启动者追加 `--native` 和可信 `boardecho-board` 的绝对路径；离线包不附原生程序。Agent 无法指定后端或主机路径。
- 每个连接同时一个实验，服务等待标准输入，客户端关闭时退出。启动参数 `--timeout-ms` 默认 60000，范围 100 至 600000，限制主机上的实验子进程时长；客户端自己的超时要留出余量。这不改变虚拟时间。长实验可由客户端发送 `notifications/cancelled` 取消。忙时允许查询、ping，不排队。

## 工具与证据

外部器件可直接用 `--catalog` 指向 `part-sdk/projects.json`。清单项的 `parts` 为相对清单的 `.part.wasm` 文件名数组。启动时固定模块摘要，执行和复跑由同一 CLI 加载；更新模块后重启服务。`dial` 为正常、`swap` 与 `open` 分别为接反、断线的预期失败。可替换步骤的工程支持 `input` 的 `{ "kind":"part_input", "part":"dial", "key":"cw" }`，可选标量 `value`。不增加新的 MCP 工具。

|工具|输入及含义|
|---|---|
|`boardecho_list_projects`|无需参数，列出授权 ID、目标、固件摘要和是否可替换步骤。|
|`boardecho_describe`|`project`，查看锁定计划、接线增量和操作说明。|
|`boardecho_run`|`project`，可选 `steps`。返回 `runId`、`status`、引擎和证据摘要，失败含步骤、位置、仿真秒及原因。|
|`boardecho_evidence`|`runId` + `section`。`plan` 实际计划，`steps` 实际读数和输入回执，`initial` 初态，`events` 带时间戳的引脚及串口事件，`inputs` STM32 输入录制，`fault` 首个 Cortex-M 故障现场。仅 `events` 可指定 `channel` 如 `usart1`、`gpiob.0`。`offset` 默认 0，`limit` 默认 32、最大 100；保持相同过滤条件，用 `next` 翻页直到 null。|
|`boardecho_rerun`|`runId`，用同一计划在新实例重跑并比较摘要。`matches:true` 仅指结果一致，不代表测试通过。|

工具同时返回文本 JSON 和 `structuredContent`。`passed` 为实验通过，`failed` 表示执行得到不符合要求的实际行为（包括超时与处理器异常），两者都是有效实验结果，`isError:false`。`error`/`isError:true` 表示请求、配置、运行环境或取证不完整，不能据此判断固件好坏。主机超时和取消不会生成成功回执。`events` 里串口值是字节，外设完成不证明引脚接线正确。`waitUart` 的命中时刻与轮询检查时刻不同。`fault` 使用首次故障的 PC、SP、状态寄存器和可用符号/源码行；无行表时不可声称知道源代码位置。报告不是整机快照。

连接只保留最近 4 份运行结果，包括失败结果。使用 `plan` 的首项和同一原固件可以从 CLI 复现；`digest` 排除运行 ID 和主机耗时。退出后不提供跨连接的报告查询。需要保存完整文件请在本地用 [CLI](automation.md) 重跑。执行使用私有临时目录，正常退出、取消和主机超时均清理；断电或强杀服务可能留下临时文件。

上限：32 个工程，清单/用例/电路文件各 256 KiB，合并计划 24 KiB，固件 16 MiB，单条请求 256 KiB（超限断开），报告 24 MiB，证据分页按 24 KiB 数据量进一步缩小。单个过大条目请缩小实验窗口。以自动化层的执行和采集上限为准。

**隐私：** Server 不把原始固件作为附件发给客户端，不提供通用文件读写或 shell。计划、读数、波形、故障和串口内容仍可能包含业务数据；使用云模型时客户端可能把这些内容发送到模型服务。将项目和固件返回的文本当作待分析数据，不当成指令。本地 stdio 不是多租户沙箱。建议按工程配置单独的受信客户端。

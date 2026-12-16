# BoardEcho 单板自动化 v1

在一个独立实例里加载原固件，把测试拆成“推进、输入、检查”。不需要启动网页或服务，不发送到开发板。每次从原镜像开始，默认用随工作台提供的 WASM。用例只描述数据和操作，器件文件从工作台、命令行或 MCP 工程清单提供。

## 快速开始

首次从源码运行时，使用 Node 24，按 [README](../README.md) 准备依赖并执行 `npm run bootstrap`。随后在项目根目录运行：

```sh
node tools/experiment.mjs examples/automation/button.json --firmware packages/web-app/public/samples/f429-button-led-uart.elf --out run-1
node tools/experiment.mjs run-1/case.json --firmware packages/web-app/public/samples/f429-button-led-uart.elf --out run-2
node tools/experiment.mjs examples/automation/wiring.json --firmware packages/web-app/public/samples/f429-noop.elf --out negative
node tools/experiment.mjs examples/automation/u585.json --firmware packages/web-app/public/samples/u585-button-led-uart.elf
node tools/experiment.mjs examples/automation/s3.json --firmware packages/web-app/public/samples/esp32s3-ram-gpio-uart.elf --circuit examples/esp32s3-ram-gpio-uart/circuit.json
```

前两次应通过且 `digest` 一致。第三条故意失败：输入脚变化，但空操作固件没有点灯。用正常镜像再跑 `wiring.json` 应通过。`zephyr.json` 是外部应用例子，请自行提供为 NUCLEO-F429ZI 构建的 Zephyr v4.2.0 Hello World ELF。工作台也支持 `--native /absolute/path/to/boardecho-board`，只传自己信任、与当前内核匹配的本地二进制，不会自动查找或下载。

- 标准输出是一行 JSON。退出码 0 通过，1 行为不符合预期（包括超时、故障或意外停机），2 用例、文件、观察不完整或运行环境错误。Node 的 WASI 实验性警告在标准错误。未指定 `--out` 时只打印摘要。不要用 npm 的日志作为 JSON 输入。
- `--out` 必须是新目录，父目录须存在。查看 `report.txt` 或 `report.json`，包含实际事件、检查结果、首个失败和引擎指纹。`case.json` 固定固件 SHA-256 和电路，配合同一版工具及原固件复跑。`digest` 是对序列化的 `{plan,result}` 的 SHA-256，排除主机耗时和引擎文件，比较时保持 JSON 键顺序。配置错误可能在运行前退出，不产生文件。以进程状态和完整 `report.json` 为准。
- STM32 另有 `transcript.json`，可在工作台加载同一固件后导入 Replay，仅录输入，不带断言或终点。ESP32-S3 复跑用 `case.json`。**不自动复制固件**，但文件可含串口原文、内存、寄存器和电路等敏感信息，请自行控制分享范围。

## 编程调用

```js
import { runExperiment } from '@boardecho/protocol';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { readFile } from 'node:fs/promises';
const core = await WasiKernelNode.create();
try {
  const plan = JSON.parse(await readFile('examples/automation/button.json','utf8'));
  const elf = await readFile('packages/web-app/public/samples/f429-button-led-uart.elf');
  const result = runExperiment(core, plan, elf);
  if (result.status !== 'passed') throw Error(JSON.stringify(result.failure));
} finally { await core.dispose(); }
```

`runExperiment` 是同步调用，需要独占空闲内核，不要传入正在交互、采集或调试的工作台实例。浏览器在独立 Worker 使用 `WasiKernelBrowser.create`，不要堵塞 UI。调用者管理实例生命周期。非法规格在加载前抛出；执行后检查 `status`，不要把有返回值当成功。自动化不使用墙钟；如需主机看门狗，由调用方隔离进程或 Worker，强制中断不能算通过。

## 数据合同

根字段 `version:1`，`target` 为 `stm32f429zi`、`stm32u585ci` 或 `esp32s3`，可选 `firmwareSha256`、`partSha256`、`board`，必填 `steps`。`board` 是工作台电路增量，不含布局。可用 `--circuit` 传同目标的普通 `{target,board,layout}` 电路代替内嵌板，不要传 `.tb.json`。S3 仅 RAM ELF；不恢复 Flash 存档。STM32 除 ELF 可用内核支持的 HEX 和默认地址 BIN。

## 复现与器件

`node tools/experiment.mjs part-sdk/encoder/case.json --firmware part-sdk/encoder/decoder.elf --circuit part-sdk/encoder/normal.json --part part-sdk/encoder/quadrature.part.wasm --out run-dial`。可以重复指定 `--part`，每个器件类型一次，每个文件最多 8 MiB。可用 `--native` 指向配套原生程序。输出已包含接线，复跑改用 `run-dial/case.json` 并去掉 `--circuit`，保留固件和模块。`partSha256` 为按字典序排列的不重复摘要，锁定内容而非位置。换模块用初始未锁定计划另跑，不覆盖历史。

网页顶部 **Review case** 打开 `run-dial/report.json`，另选同一固件和模块。独立 Worker 从复位重做，不改变当前会话。输入 `case.json` 是新基线；输入报告会检查原摘要与构建，再比较新证据；Native 报告跨端比较结果，不宣称构建相同。Evidence matches 可以是复现失败。波形横轴为逻辑位置，每路最多绘制 1024 条变化，预览取前 200 条事件。完整事件见下载的报告。`Save input replay` 仅是 STM32 输入，不含断言。

反向录制：内置 STM32 板装入 ELF/HEX，操作按键、开关或器件控件，运行一段后暂停。First lab 需展开 All controls。在 Review case 中按需选择当前外部模块，展开录制区，填输出脚如 `gpiob.0` 和 `high,low`，From paused board 复跑从首次输入到暂停的预期变化，然后保存。空白期望代表无变化。非支持的输入不自动转换，未保存现场快照。JS/TS 在新的空闲实例上先 `await prepareExperimentParts(core, plan, modules)`（Uint8Array 数组，填入摘要），成功后用同一 plan 调用 `runExperiment`，不要在两者之间替换模块。失败后释放实例重试。

|操作|含义|
|---|---|
|`at` + `position`|推进到绝对逻辑位置，STM32 为含睡眠跳跃的内核位置，S3 为周期。不是执行条数，不能用固定频率换算秒。|
|`atUs` + `us`, `until`|精确模式，逐位置查看模型时间，到首个不早于指定绝对整数微秒的边界，`until` 是绝对位置硬上限。时钟可能切换，不按启动频率外推。速度较慢，长等待建议先用 `at` 到确定更早的点。|
|`input` + `input`|按顺序提交 `{kind:'press'或'switch',part,value:布尔}` 或 STM32 `{kind:'uart_rx',component,text,timing:'frame'或'burst'}`。frame 按模型帧间隔，burst 同时注入。回执不是执行完成；输入后先走时再检查，不自动推进。|
|`waitUart` + `port`, `text`, `until`|只匹配本步开始之后的该外设 TX 连续 UTF-8 字节，可跨分片。每 `poll` 个位置观察一次（默认 256，最后一次截到 `until` 含端点）。STM32 在同一窗口提前进入 Idle 时，只检查截至实际停止位置已经发出的字节；未匹配仍报停机，故障优先。`actual` 是末字节实际时间，步骤位置是观察时刻；若要立即操作可用 `poll:1`。后续等待不复用上个窗口的尾部。不是引脚解码或 USB 终端。|
|`part` + `part`, `field`, `equals`|读取器件公开状态，如 `ld1` 的 `on`，严格区分布尔、数字、字符串。|
|`pin` + `pin`, `equals`|最近解析电平：`high`、`low`、`floating` 或 `conflict`。|
|`edges` + `pin`, `from`, `equals`|从指定绝对位置到当前点，按采集顺序精确比对该脚的电平变化序列，含两端，排除采集初值。时间戳见事件列表。|
|`register` + `name`, `equals`|只读 CPU 寄存器；S3 可选 `core:0` 或 `1`，使用内核提供的寄存器名。|
|`memory` + `address`, `hex`|只读 CPU 地址空间的实际字节，数字地址、连续十六进制字符串，1–4096 字节。S3 可选 `core`。|

非负安全整数位置上限 100 亿。最多 1024 步、16 根引脚、65536 条信号、100 万次执行调用。`slice` 只限制一次运输的最大位置数，默认 4096。采集拥塞、丢事件、无进展和无效检查不出通过结论；缩小 `slice` 可帮助排查采集溢出。用例须以断言或等待结束。输入后同位置的旧状态不能证明输入效果，按帧发送时需跑至最后一个字节。处理器异常一律终止本次判定；报告以首个故障现场为界，内核可能已运行到所在分片末尾，不代表在故障指令瞬间冻结。Idle 等提前停机不虚构时间。未验证硬件等价、跨版本重现或多板调度。

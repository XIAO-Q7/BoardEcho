# 逻辑分析仪与信号订阅（单板）

在 Circuit 画布右键 MCU 引脚，或选中连线后点 **Pin tools**，选择 **Add to Logic Analyzer**。也可以直接打开底部 **Logic Analyzer**，选引脚并点 Add pin。添加操作只传递 `PinMeta`，不会改动电路、驱动引脚或加载草稿。

- 在 F429 的 Button / LED / UART 示例，依次选 PC13、PB0，保留 UART，点 Start capture，再 Run，按住和松开 B1。Pause 后点 Stop capture。查看两路波形和 USART1 发送记录。点击两处波形可量 A、B 和时间差，近邻会吸附到事件。Zoom in 以最后一个游标为中心，拖动滑杆平移，Fit capture 恢复全览。
- U585 的 `u585-st7789-spi-dma`：按顺序添加 PA5、PA7、PA4；ESP32-S3 的 `esp32s3-ram-st7789-bars`：添加 GPIO12、GPIO11、GPIO10。选 SPI、Mode 0，从加载后尚未运行的位置开始采集。顺序是 CLK、DATA、低有效 CS。若已经运行过，先复位再开始。I²C 顺序是 SCL、SDA。
- Stop capture 仅结束采集，不暂停 CPU。切到其他页签时采集继续；禁用、卸载、复位、换固件、断开连接、GDB 接管会结束采集。旧记录显示自己的加载代次，换板会重新挂载。Clear capture 清空当前记录后可调整引脚，单击引脚名移除，Start capture 开新记录。每个单板会话同时一组采集，最多 16 路，第二个请求明确报忙。
- CSV 保留顺序、代次、位置、仿真秒数、通道和标志；开头每个引脚一行是初始电平，之后才是变化。VCD 仅导出数字引脚，时间以采集开始为零点，按仿真时间换算至皮秒，保留同时间的事件次序。Z 为悬空，X 为冲突。皮秒是文件刻度，不代表硬件精度。屏幕上重叠的短脉冲可放大或用原始文件查看。
- 内核在两次读取之间最多保留 8192 条原始事件；插件最多保留 65536 条（包括解码结果）。若溢出，保留连续前缀，报告截断，不跨间隙补线或解码。CSV 的 gap 行及 VCD 注释标记不完整。单次高密度采集可能很快填满，建议缩短窗口或减少引脚。启用精确引脚时，硬件模型会避开可能省略边沿的整段 SPI 加速，可能降低墙钟速度。

## 公开插件接口

`logic.capture` 是可替换的数字采集命令。插件可先检查 `ctx.has('logic.capture')`，再调用 `await ctx.call('logic.capture', {generation, pins: ['gpioc.13','gpiob.0']})`。使用当前会话代次、1–16 个不重复的实际引脚 ID，按传入顺序开数字采集（不含串口和解码），返回异步停止函数。命令不会运行 MCU，不会覆盖已有记录；请先停止并清空旧记录。会话变化、调试器接管、无效通道或采集租约不可用时不能按成功处理。工作台也通过公开 `PluginRegistry.has/call` 调用同一命令。卸载提供者会释放采集，不会启用被用户禁用的工具。

- `ctx.pinAction({id,title,run(pin)})` 添加画布引脚操作。`pin.id` 是协议名（如 `gpiob.0`、`gpio.5`），`pin.label` 是展示名。通过 `ctx.open('logic')` 等操作打开对应页签。返回提前撤销函数，作用域销毁时亦自动撤销。
- `const stop = await ctx.signals.subscribe({pins,uart:true,bus}, onBatch)`；`await stop()` 停止。回调会先拿到 `initial` 批次。`bus` 可省略，或传 `{kind:'spi',clock,data,select,mode}` / `{kind:'i2c',clock,data}`，相关引脚必须已经包含在 `pins` 中。接收 `SignalBatch`，包含 `generation`、`token`、`position`、`seconds`、`events`、`dropped`，结束时有 `ended`。先处理当批事件再处理结束标志。不要在 `activate` 或 `mount` 中直接返回 Promise。
- STM32 的位置是机器逻辑位置，`seconds` 来自采样当下时钟域，`uart_tx/uart_rx` 为模型发送完成或接收注入的字节（保留 flags）。S3 使用周期与事件发生的虚拟时钟量子，`uart_line` 为 UART TX 线变化，不是还原字节；USB 串行控制台不是物理 UART。SPI/I²C 仅由已观测的线端跳变得到，前者支持模式 0–3、单数据线、MSB 优先、8 位，后者识别 START、STOP、8 位字节及第九位 ACK/NACK（flags 为 0/1）。未见到有效片选或起始条件时不推断半帧内容。不是通用多总线解码器。
- 将内置 `logic-analyzer.mjs` 复制并修改插件 `id` 和 `title`，先禁用原版再用 Plugins 加载，可独立替换。脚本无需工作台私有接口或编译。仅在浏览器中加载可信本地代码；VS Code 使用随包内置版。

# 外接芯片实验 · 首批数字行为模型

**以下五个型号均未经用户实测。** 每项只实现所列功能；不是完整芯片，也不是实板精度承诺。内置 ST7789、WS2812、MPU9250、LAN8742A 和以下插件仅在器件库选型时按型号提示，仿真画布不显示该提示。纯原理元件不标；没有标记不能据此认定任意其他插件已经实测。只凭仿真、资料或另一型号的结果不能撤掉标记。

## 试用

新版浏览器工作台已经随附 LCD1602 和 BME280。在 localhost 或 HTTPS 下直接从器件库添加，无须重复加载。LCD1602 自带独立示例驱动，运行 `sh firmware/build.sh . lcd1602` 可使用 Arm GCC 14.2.1 重编。

从空白工作台选 NUCLEO-F429ZI。点击 **+ .part.wasm** 加载 `ssd1306.part.wasm`，再 **Import circuit** 导入 `ssd1306.normal.json`，**Load firmware** 选择 `ssd1306.elf`，Fit view → Run。屏幕显示 BoardEcho 和 I2C 128x64。其他三例替换文件名前缀，换器件推荐开新浏览器上下文。`open.json` 仅断开一根线，保持原镜像与判据；USART1 输出 NO，正常为 OK。时钟器件即使 MCU 已休眠也继续走时。卡片显示器件内部读数，不是主机注入固件的答案。

命令行（工作台根目录，Node 24）示例：

```sh
node tools/experiment.mjs part-sdk/devices/ssd1306.case.json --firmware part-sdk/devices/ssd1306.elf --circuit part-sdk/devices/ssd1306.normal.json --part part-sdk/devices/ssd1306.part.wasm --out oled-run
```

配套 Native 指定 `--native`；MCP 用 `--catalog` 指向本目录的 `projects.json`。`Review case` 选择上面生成的 `oled-run/report.json`、同一个 ELF 和模块。用例模板本身不含接线，必须先传 `--circuit` 或用打包的复跑用例。`npm run test:devices` 验收全部连接和断线，配置 `BOARDECHO_BOARD_BIN` 可对照原生。所有示例均为独立仿真；尤其 **W25Q 会编程并擦除存储，DS3231 会更改时钟和闹钟，不可直接拿来刷接有用户设备的板**。

## 范围与限制

固件是为本次板级接线写的 F429 应用，链接未修改的开源器件驱动。GPIO 软件总线直接操作 MCU 寄存器，**不证明片内 I²C/SPI 控制器、DMA 或特定板卡兼容**。三个 I²C 工程用 PD0 SCL、PD1 SDA、上拉与开漏；断线对照移除 SCL。应答、读回、重复起始和结束来自线电平，单主机，不模拟模拟电气、仲裁和时钟拉伸。固件用 PA9 USART1，自动化比对的是外设发出的字节。

|器件（均未经用户实测）|本次范围|限制|
|---|---|---|
|LCD1602|0x27，PCF8574 + HD44780，PD0 SCL、PD1 SDA；开关、两行文本、背光、清屏、定位|4 位写入子集；不含读回、完整忙时序、滚动和自定义字形。|
|SSD1306|地址 0x3C，PD2 复位，128×64 单色 RAM、页写入、显示开关、基本寻址及翻转|只验页模式；不含滚屏、供电、对比度和刷新时序。通用遥测字段 `mono128x64` 为 1024 字节的十六进制，8 行一页、低位在上；页面只展开像素。|
|W25Q128FV|PD0 CLK、PD1 MOSI、PD2 CS、PD3 MISO；模式 0，ID、WREN、页编程、普通/快速读、4 KiB 扇区擦除、忙态|断 MISO。24 位地址、稀疏保存最多 16 个同时写入的页，超出报错，不是完整 16 MiB 介质；无掉电持久化、保护、挂起、Quad。采用 0.7/45 ms 示例时长，不保证实物耗时。|
|BME280|0x76，校准寄存器、复位、睡眠、单次与连续测量、8 档待机间隔、忙位。温压湿补偿由 MCU 内的驱动计算|固定合成校准与原始样本，连续转换不代表环境数值会变化；不模拟滤波、噪声或真实测量误差。|
|DS3231|0x68，24 小时制日历、闰日、Alarm 1 和 PD3 开漏中断，仿真时间推进|不跟随系统时间。未验证跨世纪；不支持闹钟 2、12 小时制、方波、漂移、温度补偿及电池切换。|

### BME280 连续测量

由固件配置，无需在画布上开关。睡眠中先写 `config`（0xF5）的 `t_sb`，再写 `ctrl_hum`（0xF2），最后写 `ctrl_meas`（0xF4）。例如 `F5=00, F2=01, F4=27`（十六进制）使三个通道均为 ×1，模型每次转换约 9.3 ms，待机 0.5 ms，按仿真时间循环。`samples` 记录已完成的转换次数，不是 MCU 读取次数；`measuring` 在待机时也会为 0。

将 `ctrl_meas` 的低两位写为 `00` 停止：正在转换时先完成本轮，待机时直接睡眠。再次配置前应等转换完成。软复位 `E0=B6` 中止周期并恢复寄存器默认值。原附带 `bme280.elf` 仍演示单次测量；工作台根目录运行 `node tests/test-bme280.mjs` 可单独检查连续模式与切换。复查旧报告时仍须使用报告锁定的旧模块。

## 从源码构建

在此目录运行 `sh build.sh`，沿用 SDK 编译工具。应用使用 Arm GCC，`sh firmware/build.sh /path/to/upstream`。上游目录下需按表保留各仓库的名字及文件布局；可加第二参数指定单一实验 ID。用例内存检查对应给定编译器的布局，换工具链需按 ELF 符号 `results` 复核地址。固定版本为 Zig 0.13.0、Arm GNU GCC 15.2.1。许可见 `firmware/LICENSE.*`。

|目录|上游源码及对应手册|
|---|---|
|ssd1306|[LibDriver](https://github.com/libdriver/ssd1306/tree/0bcc8ce229608353ac699ea56bfce104318ce962) · `datasheet/ssd1306_datasheet.pdf`|
|w25qxx|[LibDriver](https://github.com/libdriver/w25qxx/tree/3038ace3b0fa582f775c0ccf09f9a3a37c383593) · `datasheet/w25q128_datasheet.pdf`|
|bme280|[Bosch Sensortec](https://github.com/boschsensortec/BME280_SensorAPI/tree/c90d419492e26dd95586598a794e65eb2760753a) · [BME280 数据手册](https://www.bosch-sensortec.com/media/boschsensortec/downloads/datasheets/bst-bme280-ds002.pdf)|
|ds3231|[LibDriver](https://github.com/libdriver/ds3231/tree/4ac023652de7dbd76a34cef4720dedf2899f4847) · `datasheet/ds3231_datasheet.pdf`|

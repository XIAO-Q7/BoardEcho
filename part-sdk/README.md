# BoardEcho Part SDK · tb-part/1

先复制[验收记录模板](MODEL-CHECKLIST.md)，按手册「开发扩展 → 外接器件建模与验收」确定依据和判据，再开发并对照。 / Copy the [validation worksheet](MODEL-CHECKLIST.md) and see “Extensions → Modelling and validating a part” in the manual. Define acceptance criteria before implementing the model.

新增 [I²C / SPI 器件实验](devices/README.md)：LCD1602、SSD1306、W25Q128FV、BME280 和 DS3231 使用同一公开接口。五个具体型号均**未经用户实测**。下方的旋转编码器是纯原理示例。

不依赖内核源码。头文件取自 BoardEcho `include/tb_part_v1.h`、`include/tb_part_v1_wasm_shim.h`（原样，见 LICENSE.headers）。接口是独立数字器件，不是工作台 JS 面板，也不改 MCU 固件。示例为理想两路正交编码器，按一次走四相，每相间隔 200 µs 仿真时间，不含触点抖动；等它完成后再点下一次。

## 编译并试用

在本目录运行 `sh build.sh`。需要 Zig（实测 0.13.0）或带 wasm-ld 的 Clang，可设置 ZIG、CLANG、WASM_LD。`sh build.sh path/to/my.c out.part.wasm` 构建自己的器件。示例含预编译 decoder.elf；只有重编 MCU 固件才需要 Arm GCC，运行 `sh encoder/build-firmware.sh`（ARM 可指定工具前缀，不含末尾横线）。

工作台选择 F429，点 **+ .part.wasm** 加载 `encoder/quadrature.part.wasm`，导入 `encoder/normal.json`，**打开本地固件** 选择 `encoder/decoder.elf`，运行，点 CW、CCW。应依次亮绿、蓝，USART1 显示 R+-。换用 swap.json（两线交换）得到 R-+，open.json（B 断开）只有 R。灯和串口由固件读 PD0/PD1 后驱动。自动化对照需要已构建的产品仓，在仓库根目录执行：

```sh
node tools/experiment.mjs part-sdk/encoder/case.json --firmware part-sdk/encoder/decoder.elf --part part-sdk/encoder/quadrature.part.wasm --circuit part-sdk/encoder/normal.json --out encoder-normal
```

## 改自己的器件

1. 从 `encoder/quadrature.c` 复制。改 descriptor 的 id、ports，schema 的 display_name、控件与参数，再改电路中的 type 和端口名。一个模块可以有多个实例，状态放实例而非共享变量。
2. create 按参数建实例并保存主机接口。reset 设初值；输入脚变化用 on_digital，面板按键用 on_input。定时器使用绝对虚拟纳秒，别读电脑时间；只有事件回调能驱动输出和安排定时器。数字 0/1/高阻为 0/1/2；当前不实现模拟和串行回调。
3. snapshot/restore 只处理本实例状态，view_json 只读。输出遵守两次调用约定：先写需要的长度，容量不足返回 1，再填字节。destroy 释放实例。更新状态布局时同步调整 state_version。
4. 自动化 `input` 用 `{ "kind":"part_input", "part":"dial", "key":"cw" }`，可传布尔、数值或文本 value。用例分开给固件和模块；模块有变化时要从未锁定的用例重新生成基准，而非篡改旧报告。只运行你选择的本地文件。不要把模拟结果当作真实板级电气测试。

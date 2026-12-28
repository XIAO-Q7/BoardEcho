# STM32H563ZI Rev X 同固件对照 · 2026-12-28

本表保留首轮现场数据。后续 TIM6 启动窗口与任务唤醒已完成独立实测及修复；当前结论见 [第五至七批](stm32h563zi-567.md)。

[支持矩阵及构建入口](stm32h563zi.md)。这是一次单板实验，不是整片、整套 Cube 或周期验收。下表取代旧版默认时钟、PLL1Q 与 RTC 保护的结论。旧版数据仍保留用于追溯。

## 板卡和方法

NUCLEO-H563ZI（板号 0878，PCB 丝印未核），STLINK-V3 V3J17M11、WSL2、AP1，约 3.29 V，DBGMCU `10076484`、容量与封装 `00040800`，TZEN 关闭。仅使用这块板的板载调试接口。用户授权不备份擦除，主 Flash 两个 Bank 的 2,097,152 B 擦后逐字节均为 FF。没有改选项字节、保护、OTP、板上供电或探针固件。随后只擦写镜像所需的主区扇区，先检查目标身份、选项及锁定状态，复位捕获后重新核对容量，再擦除、验空、编程、回读比较并从向量复位运行。ICACHE 开启时运行中通过 AP1 读 `08fff80c` 曾出现状态 `0x18`，该轮在写入前中止；不是容量变了。改为在复位捕获、ICACHE 未开时确认容量后才允许擦写。

用同一 ELF 的 `objcopy -O binary` 载荷烧录，应用及 HAL、BSP、内核均未为仿真改写。下列为 BIN SHA-256 前 12 位；探针使用 Arm GCC 15.2.1，原工程是 CubeH5 v1.6.0。板侧用只读结果区和非消费寄存器观察，BKPT 样本读停点，常驻工程短暂停核读取后恢复。两端不是同一时刻的波形采集。最后再次烧入官方 `GPIO_IOToggle`，复核映像、两个 GPIO 输入值变化并释放探针。最终仍不是空片，也不保证映像末尾以外的扇区为空。

## 13 份固件的观察边界

|固件 · BIN 前缀|实板结果|模型核验和差异|
|---|---|---|
|probe `8fec4ce3a6f2`|预填 A5，SP `200a0000`，复位 PC `08000290`，BKPT `0800038a`，结果 `543210ab,0,2048,08000000,42,3`（容量、浮点、tick 以十进制列出）|三段 SRAM、初始化、乘法、SysTick 与仿真相同；ELF/BIN/HEX 是仿真加载方式|
|identity `7da8a1cbbc92`|固件在 SystemInit 读取 SCS、Flash、RCC，32,000 拍一次中断。复位前后独立采样约 32.06 / 32.05 MHz|旧版在 `e000ef40` 停止。修订后读到 r0p4 和正确特征字；区分冷启动和热复位保留位，见下|
|dma-H563 `64f1a2a8f506`|GPDMA1 拷贝 1024 B，ISR 两次，HT 处理剩 468 B，TC 剩 0|数据、次数、结束值一致；仿真 HT 处理时剩 496 B。不是 HT 硬件置位的精确时刻|
|rtos `017b2b0ae84c`|FreeRTOS 11.2.0，TIM6 五次，ISR 请求切换四次，消息 1–5，浮点 30/60，PSP `200007a0/20000df8`，tick `0/2/5/8/11`|消息、PSP、浮点和 BKPT `0800034c` 一致；模拟切换请求五次，tick `2/5/8/11/14`。下一步隔离首次更新事件和任务就绪顺序；未按这组数值调整 CPU 或定时器|
|CRC_UserDefinedPolynomial `f8a6dfeb0320`|结果 `ef`，PB0 高|一致|
|DMA_FLASHToRAM `da39cbc136b8`|目的区 128 B 与原 Flash 数组逐字节一致，完成/错误 `1/0`|一致；不以 LED 单独判定|
|RAMCFG_WriteProtection `ffd511b88f5e`|64 次完成、零 DMA 错误。64 页每页仅前 128 B 等于源，后 896 B 全零，PC `0800038e`，main.c:580|原工程按整页 1024 B 比较，在实板和模型都失败，尚未进入写保护阶段。保留负例，不扩大 DMA 长度|
|FDCAN_Loopback `b1f354043270`|`PLL1CFGR=30417`、`CCCR=5380`、`TXBTO=7`，末帧 `ff 00` 重复 6 次、PB0 高|默认配置一致。官方模式为 EXTERNAL_LOOPBACK，不是两块板通过外置收发器互联|
|SPI_FullDuplex_ComIT_Master `d4349c172d11`|按键等待阶段 `PLL1CFGR=30417`，SPI1 时钟选择 `0`，CR1 `1000`|实板仅核对初始化。仿真有 PA7→PA6 跳线和按钮，另验 117 B，非实板总线对照|
|RTC_Alarm `b6511908ae89`|`TR=022000`、`CR=40001100`、`ALRMAR=41022030`、`ALRMASSR=56`，之后 `TR=022032` 且回调对应的 PB0 由低变高|修复后官方初始化值一致。仅实板观察到跨过 30 秒后的 LED，仿真另验短时闹钟 IRQ/W1C|
|rtc_access `5e09844afeb3`|重锁 WPR 后两路闹钟、子秒、WUTR、CR 使能和两种拒写的结果区为 `01000101,33,01000102,44,1234,7700,01000101,0,01000101,1`（十六进制）|同镜像验证保护粒度，未解除日历保护；不涵盖安全/特权配置。实板已有 LSI 备份域，仿真从未选源开始|
|DAC_SignalsGeneration `e2b87fa35177`|先 `CR=987`，通过 EXTI13 软件请求进入原 ISR 后 `CR=3987`，DHR8R1 观察到 `00/33/66/99/cc/ff`，36 次 DOR 均不在六个纯阶梯码中|WAVE1 保留符合仿真。非物理按键、非同步总线采样，未测模拟电压|
|GPIO_IOToggle `a16a722694a9`|末次释放后采 32 组 PB0/PF4 IDR，四种组合、九次变化|仿真验证交替翻转；并非用示波器逐沿对拍|

## 同版回归

`target/bench/frozen.sha256`、`images.sha256` 核对通过。`suite.log` 全特性工作区 446 通过、0 失败、46 忽略。`qualified.log` 专项 154 通过、0 失败、0 忽略，含全部 44 项默认忽略的 H563 测试，结果不与工作区相加；另两项 ESP32-S3 缺外部数据。Native `e7cc3cd5f421` 与 Chromium WASM `3ef7374a34cb`（SHA-256 前缀）重建后，原实板静态 11 字均一致，身份和 RTC 探针两端分别同值。USB 设备、外接器件与断线、U585 整帧、旧目标、GDB、UART、MCP、CLI 回归通过；这些回归不等于对相应设备做过实板测试。

## 代码和复现

- Rev X 实测 `RCC_CR=2b`，在先前 HSE 数字旁路配置后 `14002b`，`CFGR1=0`，`FLASH_ACR=13`。NRST 与 SYSRESETREQ 进入应用均为 HSI64/2，不把 SVD 的 `23` 当作此板用户态入口，也不外推到其他硅修订或未经测量的掉电重启。`identity` 的 SysTick 使用 HCLK；WSL 中两段 1.05 秒左右的主机采样只是倍频关系核对，非精密测频。模型运行时间始终来自仿真时钟。旧 RTOS 固件按 64 MHz 构建，实际时基不能再直接按每 tick 1 ms 解读。
- 核参数独立装配，复位保留。CPUID `410fd214`，SYST_CALIB `001003e8`，MVFR0–2 `10110021/11000011/40`，PFR0–1 `30/200`。没有根据 CPUID 猜测其他产品的寄存器。不等于所有特征功能都完成。
- 只在 PLL1 已就绪且 PLL1P 作 SYSCLK 时放开 Q 使能；ES0565 2.2.27 下禁止关闭，保留分频、源和其他输出保护。实板未尝试关闭正在供给系统时钟的 P。旧严格模式仅作显式反例。
- RTC3 参数区分 H5 与 U5。按 `rtc_access` 中的 DBP、WPR、ALRxE、WUTWF 条件处理选定字段。HAL 写 `ALRABINR` 后 SVD 所述的 `SS[14:0]` 镜像反映到 `ALRMASSR`，保留 MASKSS。没有拦截 HAL。
- 按[主文档](stm32h563zi.md)准备 SDK，在仓根运行 `python3 tests/h563/build.py`，然后执行 `cargo test --release --locked -p sim-probe --lib --features jit -- h563 --include-ignored --nocapture`。重建 native-host、浏览器内核后执行 `node tests/h563/compare.mjs`。这些命令只运行仿真，不自动操作硬件。新探针独立重编 BIN 一致。实板复验需另行确认板卡及授权；板上 SWD 实验脚本与原始日志均仅保留在本机 `target/bench/`，不进入自动测试或发布包。

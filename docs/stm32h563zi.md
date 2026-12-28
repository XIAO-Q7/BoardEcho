# STM32H563ZIT6 — 实验性目标，非整片验收

第五至七批的当前实测、复现和局限见 [时序、以太网和外存](stm32h563zi-567.md)。早期记录里的首次唤醒差异已经修正，不能当作当前结果。

## 证据及范围

只针对 ZI、LQFP144、非 Q、TZEN=0、主 Flash 启动。H562 与 H563 共享手册不代表都有以太网，不能套用 H573 的安全加速器。厂商资料和固件只在本地构建目录使用，不随产品分发。

- [DS14258 Rev 6](https://www.st.com/resource/en/datasheet/stm32h563zi.pdf) §5.3 表 48 等：宽 VCO、PLL 正常模式典型锁定 45 μs，LSI 启动典型 80 μs。典型时间不是校准结果。[ES0565 Rev 9](https://www.st.com/resource/en/errata_sheet/es0565-stm32h562xx563xx573xx-device-errata-stmicroelectronics.pdf) 表 2、§2.2：X 对应 0x1007；PC13/LSE 干扰、SRAMx_RST 等未建模。均仅检索了相关段落。
- [RM0481](https://www.st.com/en/microcontrollers-microprocessors/stm32h563zi.html)、Arm 100230、DDI0553、MB1404 原理图尚待全文复核（ST 直连 HTTP 567，DFP 旧 RM 链接也未取到）。冲突先挂起，不以 SVD 的 resetValue 或 HAL 轮询本身证明行为。未覆盖所有内部触发、低功耗、域别名和 errata。
- [UM3115 Rev 3](https://www.st.com/resource/en/user_manual/um3115-stm32h5-nucleo144-board-mb1404-stmicroelectronics.pdf) §11.1–2 + BSP `USE_NUCLEO_144`：LD1 PB0、LD2 PF4、LD3 PG4 高亮，B1 PC13（SB54 ON），按下为高另与 Zephyr `nucleo_h563zi-common.dtsi` 交叉核对。BSP COM1 为 USART3 PD8/PD9；两板轮询工程实际使用 USART2。按 Cube GPIO 工程取 8 MHz HSE 数字旁路输入；PHY、ST-LINK 和跳线变化不在当前板模型内。
- [CubeH5 v1.6.0](https://github.com/STMicroelectronics/STM32CubeH5/tree/v1.6.0) e25dd1b1d0e8871627e79e2d1453687f0f22835c；仅取项目所需子模块：[CMSIS Device](https://github.com/STMicroelectronics/cmsis-device-h5) 4a9d636e98543d21553ea70a3925f791f62afe34、[HAL/LL](https://github.com/STMicroelectronics/stm32h5xx-hal-driver) 2e49bfee9c1c2a1501d1aaa8b8041f40a7e5774b、BSP 2a659bfdb04c9a47b57c040798f2a43e930e4f9b。以 stm32h563xx.h、对应启动向量、CubeIDE .project 与 .ld 交叉检查；CMSIS 定义 M33/DSP/FPU/MPU、4 位 NVIC 优先级、外部 IRQ 至 130，核修订号宏与注释不一致。
- [Keil.STM32H5xx_DFP 2.3.1](https://www.keil.com/pack/Keil.STM32H5xx_DFP.2.3.1.pack) STM32H563.svd 1.8 SHA256 660c263a6f4dd818d39faecb35e6eb55cd4c56ff1451462953285c4a18b31c82；[ST open pin data](https://github.com/STMicroelectronics/STM32_open_pin_data/tree/45c04599e2e0a788c5ed9b6218dc5a28a36041f7/mcu) STM32H563ZITx.xml + IP/GPIO-STM32H56x_gpio_v1_0_Modes.xml。IP 库版本不等于硅版本。SVD 出现 GPIOI 不等于封装有 PI 引脚；GPIOB 复位值疑似沿用 A，不能盲导入。PKA、CEC 在 CMSIS 向量中出现但 SVD 缺实例，待复核。

## 装配与验收计划

1. 复用 core/image → Runtime::for_target_at → CortexM/SCB/NVIC 与 Session，不加 HAL 入口或 PC 分支。U585 的 768 KiB + 独立 16 KiB 不适用。H563 主 Flash 08000000/08100000 两个 1 MiB bank，8 KiB 扇区；SRAM1/2/3 分别 20000000+256 KiB、20040000+64 KiB、20050000+320 KiB；备份 40036400+4 KiB。OTP 08fff000+2 KiB，UID/容量/封装 08fff800/0c/0e。程序地址、调试和 DMA 必须指向同一数据。0C/30/5 域不能作为普通可写别名暴露。验证非零 RAM 启动、边界、异常与三种镜像。
2. 独立 H5 装配，不继承 U5 timer/acquisition/storage 窗口。RCC 44020c00 与 U5 共用 ENR−0x28 复位关系，但 CR、PLL 源/输出、PPRE3、TIMPRE 不同。沿 MMIO → Timed → domains.apply_domains → 引脚/IRQ，观测仅 peek。验证 VOS、HSE、PLL 未就绪、停源、分片及重置，再用 Cube GPIO_IOToggle/EXTI/RCC_ClockConfig 验收。
3. USART v2 保留原有字节模式；声明 AF 路由的实例使用独立 TDR、移位、停止位与 RX 采样。USART1/2/3 IRQ 58/59/60、双控制器 RX/TX 请求 21/22、23/24、25/26。GPDMA1/2 各 8 通道，IRQ 27–34/90–97，不能照搬 U5 16 通道。沿 dma.next_dma/dma_step、pinmux、board.parts 验证单拍、仲裁、断线、反压及 RTOS。
4. P2 从定时触发采样、持久 Flash、RTC 到实际 FDCAN 总线；P3 分离控制器和 PHY/卡/主机；P4 补权限、缓存、ECC。每批比较不同预算下 RAM、IRQ、原始边沿与暂停状态；分别记录原版/自测、Native/浏览器、实板。动态包需另验区域冲突和覆盖约束。

## 支持矩阵（按实例组，未实现项不表示已映射）

|外设|实例|实现方式|寄存器|功能|中断|DMA|引脚|时序|官方固件|实板验证|已知限制|
|---|---|---|---|---|---|---|---|---|---|---|---|
|CPU|M33、SCB、NVIC、SysTick、MPU、DWT|公共核参数化|部分实现|部分实现|部分实现|不适用|不适用|存在已知差异|仿真验证通过|部分实现|实板已对照启动、FPU 乘法、三次 SysTick 和能力寄存器；不代表周期或全部异常|
|工厂信息|Flash 容量、封装半字|只读映射|仿真验证通过|仿真验证通过|不适用|不适用|不适用|不适用|不适用|实板对照通过|仅核对 0x08fff80c 处一个字，非 Flash 读写或 UID 验证|
|存储|Flash、SRAM1–3、备份、OTP、UID|参数化独立映射|部分实现|部分实现|不适用|部分实现|不适用|存在已知差异|仿真验证通过|未实现|已验 Standby 备份保持及主 RAM 清空；ROM、完整域权限和分区保持未验|
|时钟|RCC|新 H5 时钟树和公共事件调度|部分实现|部分实现|部分实现|不适用|未实现|存在已知差异|仿真验证通过|部分实现|Rev X 实测应用入口 HSI/2、PLL1P 作系统时钟后开启 Q；其他 PLL 输出门控待核|
|系统标识|DBGMCU_IDCODE|芯片参数|仿真验证通过|仿真验证通过|不适用|不适用|不适用|不适用|不适用|实板对照通过|只确认本板 Rev X 的标识字|
|系统|DBGMCU 其他功能、ICACHE|扩展系统 IP|部分实现|部分实现|未实现|不适用|不适用|存在已知差异|部分实现|未实现|功能缓存；调试冻结未实现|
|电源|PWR|VOS、DBP、备份调节器、USB 电源及休眠调度|部分实现|部分实现|部分实现|不适用|未实现|部分实现|部分实现|未实现|已验 RTC 唤醒 Stop 切 CSI 及 Standby 重启，不代表全部唤醒源|
|存储|FLASH NS|独立时序器＋公共程序存储接口|部分实现|部分实现|仿真验证通过|未实现|不适用|部分实现|部分实现|未实现|扇区、四字、FW 部分写、重启后取指及介质恢复；未覆盖同 Bank 阻塞、ECC、选项字节|
|IO|GPIOA–H、EXTI|封装参数、复用 V2 边沿|部分实现|部分实现|仿真验证通过|未实现|部分实现|部分实现|仿真验证通过|部分实现|实板 IOToggle 两路 IDR；EXTI 软件请求不代表实体按钮|
|串行|USART1/2/3|公共 v2 引脚模式|部分实现|部分实现|部分实现|部分实现|部分实现|存在已知差异|仿真验证通过|未实现|USART1 链表、USART2 轮询、USART3 线级和双 DMA，非所有串口模式|
|串行|USART6/10/11、UART4/5/7/8/9/12、LPUART1|参数化 v2、LP 分频|部分实现|部分实现|仿真验证通过|已实现，待验证|仿真验证通过|部分实现|未实现|未实现|每实例一组 AF 线回接，未逐项覆盖异步唤醒和所有波特率|
|定时|TIM1|公共 Timer v2|部分实现|部分实现|仿真验证通过|已实现，待验证|仿真验证通过|部分实现|仿真验证通过|未实现|四路 PWM 和上升沿捕获，未验证所有刹车、死区、互补及内部通道|
|定时|TIM2、TIM6|公共 Timer v2|部分实现|部分实现|部分实现|部分实现|部分实现|部分实现|未实现|部分实现|Rev X 实测 TIM6 UG 标志窗口；仅基本定时器，DMA/TRGO 传播与完整 ITR 未校准|
|定时|TIM3/4/5/7/8/12–17|参数化 Timer v2|部分实现|部分实现|已实现，待验证|部分实现|部分实现|已实现，待验证|未实现|未实现|按实例能力映射，未逐个验收，未接 COM 和全部内部触发|
|定时|LPTIM1|公共低功耗定时器＋AF|部分实现|部分实现|仿真验证通过|已实现，待验证|仿真验证通过|部分实现|未实现|未实现|测 PB2 AF5、LSI 唤醒，非完整 Stop|
|定时|LPTIM2/3/5/6|独立门控与内核选择|部分实现|已实现，待验证|已实现，待验证|已实现，待验证|未实现|部分实现|未实现|未实现|仅接更新请求，未接捕获请求|
|定时|LPTIM4|独立门控与内核选择|部分实现|已实现，待验证|已实现，待验证|不适用|未实现|部分实现|未实现|未实现|未见该实例更新 DMA 宏|
|DMA|GPDMA1/2|公共仲裁与分拍加载、触发门控|部分实现|部分实现|部分实现|部分实现|不适用|存在已知差异|仿真验证通过|存在已知差异|GPDMA1 三个 SRAM Bank 单拍 32 位自增拷贝斜率已校准；HT 采样仍不同，非完整总线竞争|
|总线|SPI1/2|公共 SPI v2|部分实现|部分实现|部分实现|仿真验证通过|仿真验证通过|存在已知差异|部分实现|部分实现|SPI1 主机实板仅验证时钟初始化；117 B 跳线回接仅仿真|
|总线|SPI3–6|参数化 SPI v2|部分实现|部分实现|已实现，待验证|已实现，待验证|已实现，待验证|已实现，待验证|未实现|未实现|不宣称 I²S、外部音频时钟或完整 CRC|
|总线|I2C1/2|扩展公共 v2 十位寻址|部分实现|部分实现|部分实现|仿真验证通过|仿真验证通过|部分实现|仿真验证通过|未实现|I2C2 原版轮询和 DMA 从机，I2C1 主机连 BME280；多主争用等未验|
|总线|I2C3/4|参数化 v2|部分实现|部分实现|已实现，待验证|已实现，待验证|已实现，待验证|已实现，待验证|未实现|未实现|只做实例装配，未逐路固件验证|
|辅助|CRC|可编程公共核|部分实现|仿真验证通过|不适用|不适用|不适用|未实现|仿真验证通过|实板对照通过|仅原版 CRC_UserDefinedPolynomial 的 0xef；未校准 AHB 等待|
|监控|IWDG|同步更新＋独立 LSI|部分实现|部分实现|仿真验证通过|不适用|不适用|部分实现|部分实现|未实现|官方测频、启动；另用 GCC 测喂狗与复位，非实测振荡器|
|监控|WWDG|APB1 窗口计数器|部分实现|部分实现|仿真验证通过|不适用|不适用|部分实现|不适用|未实现|该板 Examples 无 WWDG；用 GCC 双重启固件|
|运行环境|FreeRTOS|上游 CM33_NTZ|不适用|仿真验证通过|仿真验证通过|不适用|不适用|部分实现|不适用|实板对照通过|仅同 ELF 的 18 字结果区和 BKPT，含首次唤醒；非周期等价|
|模拟|ADC1|12 位 SAR 主实例|部分实现|部分实现|仿真验证通过|仿真验证通过|仿真验证通过|部分实现|部分实现|未实现|PC0 软件启动首样、模拟看门狗；未验整个长缓冲|
|模拟|ADC2|12 位 SAR 从实例，独立模式|部分实现|部分实现|已实现，待验证|仿真验证通过|仿真验证通过|部分实现|未实现|未实现|PA4 定时触发；不支持双 ADC 同步模式|
|模拟|ADC12 common|共享 CCR、CSR/CDR|部分实现|部分实现|不适用|未实现|不适用|部分实现|部分实现|未实现|不实现双模式打包 DMA|
|模拟|DAC1 CH1|公共 DAC＋定时锁存|部分实现|部分实现|仿真验证通过|仿真验证通过|仿真验证通过|部分实现|部分实现|部分实现|Signals 切换后 WAVE1 保留，实板与仿真均非纯阶梯；未测模拟电压|
|模拟|DAC1 CH2|同核，PA5|部分实现|已实现，待验证|已实现，待验证|已实现，待验证|已实现，待验证|部分实现|未实现|未实现|未用独立原版固件覆盖|
|模拟|VREFBUF|H5 控制及稳定事件|部分实现|部分实现|不适用|不适用|未实现|部分实现|未实现|未实现|仅控制、门控和 VRR，未驱动真实参考电压网络|
|模拟|DTS|虚拟标定点、采样计数和阈值|部分实现|部分实现|仿真验证通过|不适用|不适用|部分实现|仿真验证通过|未实现|固定虚拟工作点；无热动态或实板校准|
|备份|RTC|RTC3＋H5 时钟/DBP|部分实现|部分实现|仿真验证通过|不适用|未实现|部分实现|部分实现|部分实现|原版闹钟配置、锁定写入探针对齐；完整 30 秒回调仅板上观察|
|备份|TAMP|复用备份寄存器|部分实现|部分实现|未实现|不适用|未实现|不适用|部分实现|未实现|只测 BKP、写保护和 VSWRST；无外部防拆输入|
|工业|FDCAN1|M_CAN、独立 RAM、共享帧总线|部分实现|部分实现|仿真验证通过|不适用|未实现|部分实现|仿真验证通过|实板对照通过|仅官方 FDCAN_Loopback 三帧，非外部收发器及多板总线|
|工业|FDCAN2|M_CAN、独立 RAM、共享帧总线|部分实现|部分实现|仿真验证通过|不适用|未实现|部分实现|未实现|未实现|同 Machine 两节点；非收发器及引脚级差分线|
|运算|RNG|可重放源＋定时补数|部分实现|部分实现|仿真验证通过|不适用|不适用|部分实现|仿真验证通过|未实现|非熵源，不得用于密钥或安全测试结论|
|运算|CORDIC|定点圆周旋转|部分实现|部分实现|仿真验证通过|仿真验证通过|不适用|部分实现|仿真验证通过|未实现|只支持正余弦、零缩放，未做全函数或逐位校准|
|运算|FMAC|Q15 FIR/IIR、缓冲与阈值|部分实现|部分实现|仿真验证通过|部分实现|不适用|部分实现|仿真验证通过|未实现|官方 IIR 输出 DMA；输入 DMA、极值及异常组合未全验|
|运算|HASH、PKA|待确认|未实现|未实现|未实现|未实现|不适用|未实现|未实现|未实现|不能按 H573 装配|
|高速|USB DRD FS 设备端|独立 32 位 PMA + 主机事务|部分实现|部分实现|仿真验证通过|不适用|未实现|部分实现|未实现|未实现|TinyUSB 上游 HID、CDC、MSC 已测，非 ST USBX；无 D+/D− 波形|
|高速|USB DRD FS 主机端|待实现|未实现|未实现|未实现|不适用|未实现|未实现|未实现|未实现|外部测试主机不等于 MCU 主机模式|
|高速|ETH MAC + DMA|QoS 描述符、共用帧引擎和板外 PHY|部分实现|部分实现|仿真验证通过|部分实现|部分实现|部分实现|部分实现|未实现|HAL 初始化、MDIO、固件 ARP；RMII 为连线约束加帧时序，无逐位波形或完整协议栈|
|高速|OCTOSPI1|间接 SDR、自动轮询、读映射、GPDMA 请求 57|部分实现|部分实现|仿真验证通过|部分实现|部分实现|部分实现|部分实现|未实现|1 MiB 板外测试 NOR，单线和四线读、真实 Thumb XIP；无八线 DTR、HyperBus 和逐拍取指等待|
|高速|DLYB_OCTOSPI1|独立寄存器窗口、测量事件|部分实现|部分实现|不适用|不适用|不适用|部分实现|未实现|未实现|虚拟抽头，不是硅片标定；SDMMC 的 DLYB 未接入|
|高速|FMC、SDMMC1/2、I3C1、SAI1/2、I2S1–3、DCMI/PSSI、UCPD1、CEC|待确认|未实现|未实现|未实现|未实现|未实现|未实现|未实现|未实现|不在第五至七批内|
|系统扩展|SBS|补偿通道及就绪事件|部分实现|部分实现|不适用|不适用|未实现|部分实现|未实现|未实现|部分配置只存值且报告限制；未验电气特性|
|系统扩展|RAMCFG SRAM2|密钥、擦除、页保护|部分实现|部分实现|未实现|仿真验证通过|不适用|部分实现|存在已知差异|部分实现|原工程校验失败在实板复现；尚未进入写保护阶段，ECC 未实现|
|系统扩展|RAMCFG SRAM1/3/BKPRAM|独立擦除期限|部分实现|已实现，待验证|未实现|未实现|不适用|部分实现|未实现|未实现|非全实例验证，未实现 ECC|
|系统扩展|DCACHE1|维护命令、忙和中断|部分实现|部分实现|仿真验证通过|不适用|不适用|部分实现|未实现|未实现|无缓存行、写回、命中计数和一致性模拟|
|时钟|CRS|同步间隔与丢失事件|部分实现|部分实现|仿真验证通过|不适用|未实现|部分实现|未实现|未实现|已验 USB SOF 与参考丢失，未模拟完整自动调谐|
|系统扩展|GTZC、SAU、SDMMC DLYB|待确认|未实现|未实现|未实现|不适用|未实现|未实现|未实现|未实现|不提供安全域支持|


## 复现（仓根）

需要 Rust + wasm32-wasip1、Python 3、Node 24、Arm GNU GCC、clang/llvm-ar 和 wasi-libc 头。实测 xPack Arm GCC 15.2.1、Cargo 1.99.1、LLVM 18。工具不在 PATH 时设置 CROSS_COMPILE（含 `arm-none-eabi-` 前缀）、WASI_INCLUDE_DIR、CC_wasm32_wasip1、AR_wasm32_wasip1。不要用 cargo clean 清掉本地 SDK。也可将 SDK 独立放置并设置 CUBE_H5。

```sh
export CARGO_TARGET_DIR="$PWD/target"
python3 tools/setup_dependencies.py
mkdir -p target/h5
git clone --depth 1 --branch v1.6.0 https://github.com/STMicroelectronics/STM32CubeH5.git target/h5/Cube
git -C target/h5/Cube submodule update --init --depth 1 Drivers/STM32H5xx_HAL_Driver Drivers/CMSIS/Device/ST/STM32H5xx Drivers/BSP/STM32H5xx_Nucleo
git clone --branch V11.2.0 --depth 1 https://github.com/FreeRTOS/FreeRTOS-Kernel.git target/h5/FreeRTOS-Kernel
git clone --branch 0.18.0 --depth 1 https://github.com/hathach/tinyusb.git target/h5/tinyusb
test "$(git -C target/h5/tinyusb rev-parse HEAD)" = 86ad6e56c1700e85f1c5678607a762cfe3aa2f47
# 也可设置 TINYUSB 指向同一版本根目录。只用于本地编译，不随产品发行。
# 已有 checkout 可设置 FREERTOS_KERNEL，路径指向内核根，非 ThreadX wrapper。
python3 tests/h563/build.py
cargo test --locked --release --workspace --all-features -j6 -- --test-threads=6
cargo test --locked --release -p sim-probe --lib --features jit -- h563 dma::pacing ip::gpdma::tests slave_fifo_tests ip::adc ip::dac ip::iwdg ip::wwdg ip::fdcan ip::rtc ip::flash ip::lptim ip::rng ip::otgfs --include-ignored --nocapture --test-threads=5
npm ci --include=dev --ignore-scripts
npm run check && npm run build -w @boardecho/local-bridge
bash tools/build_kernel.sh
cargo build --locked --release -p boardecho-runtime --features native-host
export BOARDECHO_BOARD_BIN="$PWD/target/release/boardecho-board"
node tests/h563/compare.mjs
# 需本地 part-sdk/devices/{bme280,w25q128}.part.wasm；可用 sh part-sdk/devices/build.sh 构建
node tests/h563/parts.mjs
node tools/experiment.mjs tests/h563/exti.json --firmware target/h5/GPIO_EXTI/app.elf
node tools/experiment.mjs tests/h563/exti.json --firmware target/h5/GPIO_EXTI/app.elf --native "$BOARDECHO_BOARD_BIN"
```

浏览器用 tests/browser.mjs 的本地 Playwright Chromium（或指定 CHROMIUM_PATH），请求拦截只供应本地文件。构建脚本读取 CubeIDE `.project` 的 C 文件和工程自带启动汇编、链接脚本，在 SDK 外按 `-O2 -g -mcpu=cortex-m33 -mthumb -mfpu=fpv5-sp-d16 -mfloat-abi=hard` 编译，链接 nano/nosys；有未用系统调用的 linker warning。并非声称与 ST 预编译文件或 CubeIDE 默认优化级别一致。

可选资料索引（不作为 guest 运行输入）：将上述 DFP 中 `CMSIS/SVD/STM32H563.svd` 取到 `target/h5/STM32H563.svd`，ST 仓指定版本的两个 XML 分别放为同目录 `pins.xml`、`af.xml`。`python3 -B tests/h563/inventory.py` 校验 SHA256、运行目标预处理，生成 `target/h5/inventory.json`，供寄存器偏移、访问属性、复位、时钟使能/复位字段、向量、请求和焊盘复核。144 个封装位置含 112 个 GPIO，PD8/PD9 对应 77/78 脚 AF7；128 个命名外部 IRQ、两组各 128 个请求宏，201 条 SVD 窗口记录含域别名，66 个布局。空 AF 列表仅表示未找到 AF 编号，字段属性 null 为源文件未显式指定。不能按窗口数量计算外设或进度。安全地址 Flash 0x0c000000、SRAM 0x30000000 起、外设 0x50000000 起；系统 Flash NS 0x0bf80000+64 KiB、EDATA 0x09000000、OBK 0x0bfd0000 尚未实现，不提供伪 ROM。

## 2026-12-28 本地仿真记录

以下为分批历史记录，64 MHz 默认启动、PLL1Q 严格失败、RTC 写保护与后续只读比对中的差异均描述当时版本。当前结论以支持矩阵和 [Rev X 同固件实测](stm32h563zi-hil.md) 为准。

|输入（BIN SHA256 前 12 位）|实测判据|环境|
|---|---|---|
|probe `8fec4ce3a6f2`|原厂启动、预填非零 SRAM、.data/.bss、容量/VTOR、跨 SRAM、反汇编确认 VMUL.F32、WFI 和 3 次 SysTick；ELF/BIN/HEX 都在位置 3224 执行固件 BKPT，64 MHz|Native|
|GPIO_EXTI `65d14f9521fe`|8 MHz HSE /4 ×250 /2，SWS=PLL1，ACR latency 5，ICACHE EN；B1 两次按下不翻转、释放后 PB0 各翻转一次，下降沿 pending 撤销；5 个位置 50000–70000 的 PC、执行计数、时钟、仿真秒和器件状态相同|Native、Chromium WASM、CLI 双端|
|GPIO_IOToggle `a16a722694a9`|PB0 先高，PF4 在位置 24050000 仍低，26050000 已高。仿真约 104.257 ms；同机并行构建时本次运行调用合计约 33.234 s，约 0.00314 倍实时|Native 标量 release|
|RCC_ClockConfig `0dfe2d542cfd`|B1 三次输入后 PLL1 源 HSE→HSI→CSI→HSE，各稳态 250 MHz。仿真约 312.559 ms；运行调用合计约 103.33 s，约 0.00302 倍实时|Native 标量 release|
|DMA_FLASHToRAM `da39cbc136b8`|原版中断回调和程序自身比较 128 B，LD1 亮、LD3 灭。旧无间隔 65 条同刻；临时一拍间隔 5872–5936；公共修复按 ACR 延迟后 5877–6096（含块边界），取消/恢复及单事件预算与整体运行的原始 trace、PC、640 KiB 主 RAM 一致|Native|
|UART_TwoBoards_ComPolling `382a0af497b9`|官方发送端 USART2 PD5/PD6 AF7、9600 8N1；B1 启动，独立 64 MHz 仿真对端 USART3 PD9 从真实电平采到 111 B，仅将 RDR 结果经 PD8 发回。固件接收后自行比较，LD1 亮，LD3 灭。对端是测试进程驱动的独立控制器，按两端时钟换算分段交付边沿，不是第二份官方固件或实板|Native|

上一批（公共 DMA 修复前）专项 10 通过。`cargo test --locked --release --workspace --all-features` 合计 388 通过、7 忽略（其中 5 个 H563 外部构建测试另跑，另两个需要 S3 外部测量或 ROM）。无 JIT 的默认特性另有 S3 `public_fast_load_keeps_the_other_session_scalar` 断言 BoundedBatch/Scalar 不符，基线 0b58804 独立导出亦复现，未修改 S3。原有回归复用主工作树已构建且对应源码无修改的样例、器件与 discovery fixture，非全新重编。全新环境用仓库 `npm run assets` 准备这些资产（另需 Xtensa 工具）。`node tests/test-native-board.mjs` 的 F429/U585/S3 五个样例及 S3 GDB 通过；`npm run check`、现有 `node tests/test-mcp.mjs` 通过。没有实板对照。此处未验证所有工作台交互、快照、低功耗及调试操作；浏览器一致性不等于周期精度。

另用 `node tools/mcp.mjs --catalog tests/h563/projects.json` 和追加 `--native target/release/boardecho-board` 两种 stdio 配置，分别完成 initialize、initialized、tools/call `boardecho_run`（project 为 `h563-exti`）。两端均返回 passed，实测 ELF SHA256 `209a27dd0598bc7c53f4082ae61701f6fd13679f594cdaa6c86eb03555c1d02c`。此为含本地调试路径的 ELF 身份，不要求换目录后哈希相同。

### 历史基线：公共 DMA 和首批引脚 USART 更新后复验

工作区 release 全特性 401 通过、0 失败、9 忽略。H563 和总线专项单独 25 通过，含前述忽略的 7 个固件测试；这两组有重叠，不相加。另两个 S3 外部资源测试未跑。F429、U585、H563 各自的独立 GCC 中断探针在 Native 和 Chromium 读取到相同的部分复制窗口及两次中断；[详情和实板清单](stm32-dma-timing.md)。原示例回归、U585 完整显示帧、串口输入/重放、CLI 双端、MCP 现有回归和前端检查通过。此次未做实物测量，也未将前一批标量耗时当作本次加速性能。

### 历史基线：链表、TIM、SPI、I²C

`target/io/qualified.log`：专项 51 通过，包含门控负例和非默认时钟实验，**并非 51 个原版工程**。`target/io/suite.log`：全工作区 release all-features 414 通过、0 失败、18 忽略，其中 16 项 H563 构建依赖测试另在专项中运行；2 个 S3 外部资源测试未跑。两组有重叠。`tests/h563/build.py` 在独立目录重编下表九份 BIN 均逐字节相同。示例工程在 CubeH5 `Projects/NUCLEO-H563ZI/Examples`，未改固件源码；符号只供测试读取变量，生产模型不使用示例名、符号或程序位置。使用原有 xPack 和本地生成的 Part 模块。没有进行硬件对照。

|输入及 BIN SHA256 前 12 位|实测与边界|环境|
|---|---|---|
|DMA_LinkedList `95c828127e8f`|GPDMA1 CH7，三段 32/64/96 B，源目标 RAM 相同，完成回调置位且无错误；124 笔含描述符和块边界。原先首个 BNDT=0 且 CTR2 尚未载入时错误地等待未连接的请求|Native|
|UART_TwoBoards_ComDMAlinkedlist `561150f1327e`|发送端 USART1 PB14/PB15 AF4，9600 8N1。独立时钟的对端从 PD9 采样 384 B，PD8 逐位发回。三对 128 B 缓冲区一致，并验证 TX 回调置 LD1、RX 回调清 LD1、前台比较后再置 LD1|Native|
|TIM_PWMOutput `cc560807b4ea`|PE9/11/13/14 四路 TIM1 PWM，稳定周期 10000 位置，高电平分别 5000/3750/2500/1250；250 MHz 下 25 kHz|Native|
|TIM_InputCapture `e5997176acd1`|PE11 两个上升沿间隔 10000 位置，原固件经 TIM1_CC 中断记录差值 10000、频率 25000 Hz。另有 TIM2 PA0 → TIM1 PE11 真实线网回接和断线负例|Native|
|SPI_FullDuplex_ComIT_Slave `6e5a45ca068f`|SPI1 从机，测试端操作 SPI2 PB13/14/15 经三根线连接 PA5/6/7。MISO/MOSI 双向各 117 B；原先仅软件选中就报 UDR，随后发现 CPHA=0 预置首位多放出一个 FIFO 空位导致最后一个字节溢出。现验证从机缓冲、双向数据和灯态|Native|
|SPI_FullDuplex_ComIT_Master `d4349c172d11`|**默认未通过**。严格门控下 SPI1 CTSIZE 保持 117，接收区不变。仅在独立的输出门控实验中，PA7→PA6 被动回接 117 B 成功，不是两份官方主从同时运行|Native|
|I2C_TwoBoards_ComPolling `e50472c3f418`|默认编译的是 I2C2 从机，十位地址 0x30F，PF1/PF0 AF4。测试端操作 I2C1 PB6/PB7 发送 162 B 并读回；核对从机 RAM 与主机接收数据|Native|
|I2C_TwoBoards_ComDMA `120701d34c57`|同一电气接法，原固件走 GPDMA1 通道 5/6，双向各 150 B；另测低地址错误 NACK、两段地址匹配和时钟拉伸|Native|
|buses `460b90dd1d50`|裸机 SPI1 用 CLKP/HSI，TX 和 RX 分别走 GPDMA1/2，PA4 CS、PA5/6/7 接 W25Q128；I2C1 PB6/7 以重复 START 读 BME280。读得 EF4018、60；断开 MISO 后前者失效，断开 SDA 后 NACK。三个场景比较 RAM、PC、执行数与位置|Native / Chromium WASM|

`tests/h563/parts.mjs` 注册独立的 `part-sdk/devices` 模块，未在 MCU 中实现从设备回包。I²C 和 SPI 官方从机测试中的对端由测试代码以 MMIO 驱动另一控制器；两个控制器共用一台 Machine，互相只能通过真实线网收发，不代表两块实板或两套完整固件同步。旧目标原有五例、U585 SPI DMA 完整显示帧、S3 GDB、UART 重放、MCP 与 CLI 双端 EXTI 仍通过。新装配使用封装交集中的 71 条串口、86 条计时通道、65 条 SPI 和 21 条 I²C AF；这些是连接数量而非行为覆盖率。

#### PLL1Q 未决项及上板计划

`stm32h5xx_hal_rcc.c` 启动 PLL1 时开 P；`stm32h5xx_hal_rcc_ex.c` 选择 SPI1 的 PLL1Q 时才执行 QEN 写。`stm32h5xx_ll_rcc.h` 的 LL_RCC_PLL1Q_Enable 注释及 DFP SVD 要求停 PLL 再写。[ES0565 Rev 9 §2.2.27](https://www.st.com/resource/en/errata_sheet/es0565-stm32h562xx563xx573xx-device-errata-stmicroelectronics.pdf) 说明以 PLL1P 作 SYSCLK 时禁用保护误作用于 Q，不能单凭此条判定运行中从 0 写 1 必然有效。默认按写保护处理，保留诊断。`live_pll_outputs` 只用于隔离实验，默认关闭，不改变源、锁定、倍频或 P 输出；不把实验输出当作兼容性证明。

实板获授权后先记板版次、REV_ID；同一原始 ELF 只读记录 PLL1 启动及 HAL 选源后的 CR、PLL1CFGR、PLL1DIVR、CCIPR3 与 PA5 波形，再用独立最小固件对比停 PLL 预开 Q 与锁定后开 Q。不要在 SYSCLK 使用 PLL1P 时尝试关 P。并行登记触发极性/过载、跨控制器 TCF、APB 分频、PWM/捕获、SPI 首尾位和 I²C 10 位重复 START，沿用 [DMA 待测说明](stm32-dma-timing.md)。

#### 仍有限制

GPDMA 覆盖 TIM2/15/12 TRGO（选择号 34/35/36）及两组通道 TCF（18–33）；只有完成标志保留独立上升和清除下降时刻，定时器脉冲两边沿在当前粒度合并。测试含块、重复块、链表加载、单次/突发触发、过载 W1C 和请求共存。未覆盖全部 EXTI/LPTIM/RTC 等触发源、所有循环链表和 2D 组合。TIM 内部主从矩阵、COM、刹车、DMA burst、低功耗及各通道板级精度未全验。SPI 外部音频源未接，I²C SMBus、滤波、模拟上升时间及复杂仲裁未验。不将 JIT 编入视为热点命中，也不将逻辑位置等同真实总线周期。

### 校验、监控与模拟链路设计

CRC 复用可编程核；WWDG 按 APB1 及 WDGTB 分频，IWDG 使用独立 LSI 时间域，区分配置同步、计数器装载、中断与复位。TIM15 捕获来自 RCC 的 MCO2，不注入测量值。RTOS 用官方 FreeRTOS 内核及 ARM_CM33_NTZ 端口编译独立应用。ADC1、ADC2 分开寻址，共享公共时钟配置，采样与转换分开，DAC 触发输出与下一笔 DMA 补数分开。用外部模拟量、内部触发、反例和原版 Cube 工程分层验证。

### 历史基线：校验、监控与模拟链路实跑记录

仍为 TZEN=0，未连接实板。依照当前 DFP 的 IWDG/WWDG/CRC/ADC/DAC 寄存器说明，交叉检查 CubeH5 v1.6.0 的 HAL/LL、CMSIS 与 `pins.xml`；未补获 RM0481 全文，时间参数不是硅片标定值。上游 [FreeRTOS-Kernel V11.2.0](https://github.com/FreeRTOS/FreeRTOS-Kernel/tree/0adc196d4bd52a2d91102b525b0aafc1e14a2386)（MIT）仅在忽略的构建目录；使用 `portable/GCC/ARM_CM33_NTZ/non_secure`，非 ThreadX 包装层。编译器和 SDK 不随产品分发。下表短哈希为 BIN 的 SHA-256 前缀；独立目录复编这九个 BIN 字节相同，不代表 ELF 调试路径一致。

|工程 / BIN|实际判据|范围|
|---|---|---|
|CRC_UserDefinedPolynomial `f8a6dfeb0320`|多项式 0x9B，原程序 `uwCRCValue`=0xEF，PB0 亮。另测混合 32/16/8 位 DR 写入 123456789，CRC-16 为 0x29B1，关钟写无效、复位恢复多项式|官方 ELF + MMIO|
|IWDG_Reset `042dd51a5b66`|TIM15 TI1 选择 6，MCO2=LSI/1，捕获预分频 8，真实中断两次；`uwLsiFreq`=32000，RLR=1000、ONF=1|官方 ELF 到启动，未跑完 990 ms 喂狗循环或按钮超时|
|watch `9288091fc913`|WWDG IRQ0、IWDG IRQ35 均第一次预警时续喂、第二次不喂，由 CPU 再次执行启动文件，保留 SRAM2；RSR 依次 0x0C000000 → 0x44000000 → 0x24000000，RMVF 后 0。另验过早喂窗口狗、分频相位、LSI 强制请求及同步忙标志|GCC，非官方 WWDG 工程|
|rtos `017b2b0ae84c`|HSI 64 MHz、1 kHz tick，TIM6 每 3 ms 中断；信号量唤醒发送任务 5 次，优先级更高的接收任务按序收到 1–5，tick=2/5/8/11/14；PSP 不同，跨切换浮点累计量放大 4 倍后为 30、60。反汇编见 s16、s17 运算及 PendSV 保存恢复 s16–s31|自编任务、未修改的上游内核|
|ADC_SingleConversion_TriggerSW_DMA `c1c3b5f21559`|两次独立启动，PC0/INP10 输入 1.1 V、2.2 V；GPDMA1 CH1 首个半字分别为 1365、2730。未把首样等同于完整长缓冲和多圈链表|官方 ELF|
|ADC_AnalogWatchdog `b8643a6c7510`|同一次启动，PC0 从 1.1 V 变到 2.2 V，AWD1 状态从 0 变 1，中断回调保存 2730|官方 ELF|
|DAC_SimpleConversion `921cc96bf723`|B1 输入前后 DOR1 由 0xFF0 到 0x7F0；该工程使用采样保持模式，本次仅验数字码，不模拟保持电容|官方 ELF|
|DAC_SignalsGeneration `e2b87fa35177`|TIM1 每 2048 个位置触发，初始三角波每次加 1；B1 后 DHR 以 0/330/660/990/CC0/FF0（十六进制）循环，未欠载。DOR 仍叠加三角波，**未通过纯阶梯波判据**|官方 ELF，存在差异|
|stream `4dc02fb4c891`|TIM6 每 8192 个位置触发 DAC1 CH1 和 ADC2；GPDMA1 CH0 从 RAM 补写 DHR，PA4 由 ADC2 INP18 采样，GPDMA2 CH0 写 RAM。两边启动前 BNDT=16，结束 CSR 均为 0x301；样本 128/512/1024/1536/2048/2559/3071/3583，DOR=3584，下一笔 DHR=4095。位置 62000 处另比整段与单事件分片、取消恢复后的 PC、原始 trace 和 640 KiB SRAM|GCC，引脚同焊盘功能回接|

#### 模拟链路阶段验收（历史计数）

同一份 `target/sense/frozen.sha256` 输入：全特性工作区 **423 通过、0 失败、28 忽略**。专项 `qualified.log` **82 通过、0 失败**（宿主耗时 114.72 秒），覆盖前述被忽略的 26 项 H563 外部固件测试；两项 S3 缺外部测量数据及 ROM/队列镜像仍忽略。专项含重叠项、差异判据和负例，不可相加或解释为官方工程数。

`compare.log` 的 `NativeBoard` 和真实 Chromium `WasiKernelBrowser` 对同 ELF 比较结果 RAM、PC、执行数、位置与仿真秒，另有每例独立断言。watch：6379 条、位置 131009、0.002047015625 s；rtos：30574 条、位置 979671、0.015307359375 s；stream：70437 条、位置 70437、0.001100578125 s。这些秒数是仿真时间，不是宿主速度。六份新增 Cube 例在 Native 跑，不声称逐例浏览器复验。旧芯片五例、S3 GDB、U585 SPI DMA 完整显示帧、跨芯片 DMA HT/TC、Part 接线/断线、UART 重放、MCP 及双端 CLI 通过，CLI EXTI 摘要一致。前端检查零错误零警告，Clippy 非 `-D warnings`；既有死代码、依赖和 nosys 链接警告仍在。

#### 模拟与看门狗的证据边界、上板清单

- ADC1/2 窗口 0x42028000、0x42028100，各 0x100，公共块 0x42028300。IRQ37/69；DAC1 0x42028400、IRQ38。两组 GPDMA 的请求号依次为 ADC1=0、ADC2=1、DAC1 CH1=2、CH2=3。ADC 通道 0/18/19 是 PA0/4/5，不能套用 U5 的内部通道。ADC1 16/17 和 ADC2 16 的温度、VREFINT、VBAT/4 是标称电压，未与工厂校准区联验。完整通道和 TIM 选择见 `chip/h563/analog.rs`。
- 使用 CCR.CKMODE 或 ADCDACSEL 和 PRESC，按采样半周期及分辨率算期限。在 EOSMP 锁存，引脚之后变化不改变本次结果。另测门控停/续、复位、2 倍过采样、两通道扫描、注入组和读清。校准时长 128 ADC 周期和使能 2 周期为近似；没有精确稳压器、差分、全注入队列、自动等待、采样阻抗、全部写保护和多模式。ADC 计数按满量程 4095，DAC 电压按 code/4096；不是对实测传递函数的声明。
- 外部 DAC 触发锁存当前 DHR、请求下一笔，延迟 3 个位置更新 DOR。未建立模拟建立时间、DAC 独立采样保持时钟、精确欠载响应、动态时钟全组合。上板对照 `DAC_SignalsGeneration`：保留同 ELF，按 B1 前后记录 CR、DHR、DOR、TIM1、换波相位、PA4 示波器波形。应用 `DAC_Ch1_EscalatorConfig` 只调用 Init 和 Start_DMA；HAL DeInit 委托 MSP，工程只关时钟，未断言 DAC1RST，未重新执行 ConfigChannel 清 WAVE。仿真 CR=0x3987，WAVE1=2。未通过关钟清寄存器伪造纯阶梯波；是否与硅片相同待测。
- IWDG 更新暂按 3 个标称 LSI 周期，时间换算允许一位置取整；实测需核对 LSI 冷启动/离散、首个递减相位、低计数窗口、EWIT 边界、DBG 冻结和不同复位类型。WWDG 测 APB 分频切换、EWIF 至复位间隔和关钟续计。RTOS 需补密集嵌套、长时运行及浮点异常；本批不宣称这些路径完成。

### 非易失、备份与运算路径设计

H563 的 NSKEYR、NSCR、NSSR、NSCCR 与 U5 不同，新建非安全 Flash 时序器，复用 Runtime 的程序存储边界，在完成期限才提交，覆盖两 Bank 的扇区、四字编程、跨复位执行。RTC3/TAMP 复用独立于 APB 的日历，PWR DBP 与备份域复位需分开；LPTIM 走各自内核时钟。FDCAN 两实例须分离寄存器和消息 RAM，不把第二个控制器映入第一实例窗口。RNG 使用可重放测试源，不提供真实熵。CORDIC、FMAC 由独立计算状态机提供双 DMA 请求。以上按 SVD、封装和 CubeH5 HAL/LL 核对后逐项验证。

### 历史基线：非易失、备份与运算实跑记录

范围仍是 H563ZIT6 非安全主区。主要核对 DFP 2.3.1 / SVD 1.8、`stm32h563xx.h`、CubeH5 v1.6.0 的 `stm32h5xx_hal_{flash,flash_ex,rtc,rtc_ex,lptim,fdcan,rng,cordic,fmac}.c`、LL 头和 NUCLEO-H563ZI 工程。未取得 RM0481 全本；有分歧的行为不放宽默认配置。仅仿真，不要将 `retain` 或官方擦写例烧到板上，它们会改写非易失存储。SDK、工具链和镜像不随产品分发。

|工程 / BIN SHA-256 前缀|实际结果|证据边界|
|---|---|---|
|retain `c0b7fd486b4c`|Bank 2 末扇区擦除、最后 16 字节四次写，首次写后 WBNE=1，完整写后 BSY=1；IRQ6 两次。软复位重新上锁，从 `0x081ffff0` 执行新指令返回 42，末字 789，已提交介质回读一致。PC=0x0800033e，299 条指令、位置 133407、0.002084484375 仿真秒|自编 GCC，Native / Chromium 相同|
|wake `4e71a8ba2f12`|无 SysTick，WFI 两次，经 LPTIM1 和 RTC 唤醒，RTC MISR=4；重启后 BKP1=0x13572468；DBP=0 时写入无效，解锁后 VSWRST 清零。PC=0x08000380，5419 条指令、位置 133381、0.002084078125 仿真秒|自编 GCC，Native / Chromium 相同|
|FLASH_EraseProgram `57c569f74bd7`|原固件解锁并开始 Bank 1 扇区 3 擦除，位置 150000 时 NSCR=0xC4、NSSR=1|Native 仅到首次忙，不计全工程通过|
|RTC_LSI `ab135d990566`|BKP1=0x32F2；按下再释放 B1 后，TIM16 TI1 捕获测得 32000 Hz。观察时 CR=0x40000000，未确认官方唤醒定时器启用|Native 局部通过|
|RTC_Alarm `b6511908ae89`|执行到显示循环，TR=0x022000，目标 02:20:30 未写入 ALRMAR，ALRAE/ALRAIE 未生效|Native 严格 WPR 负例，未通过|
|FDCAN_Loopback `b1f354043270`|工程使用 FDCAN1 外部回环模式、PLL1Q。默认锁定后 QEN=0，TXBTO=0，接收区全零。仅同 ELF 的独立运行时开门实验中 TXBTO=7、两 FIFO 三帧比较成功、末帧 12 字节为 FF/00 交替，LD1 亮|Native 默认未通过；实验不证明外部总线|
|RNG_MultiRNG `735254072ef5`|B1 后原固件取得 8 个非零字；另测无内核钟不就绪、CLKDIV=7 延迟、IRQ114、peek 不消费、读后重新计时|Native，仅可重放测试数据|
|CORDIC_Sin_DMA `b0c82a02f245`|双 DMA 的 64 个 Q1.31 结果；对 Cube 32 位回绕残差和独立饱和正弦的最大误差均为 220，门限 4096，LD1 亮。参考表正、负峰都写 0x80000000，不能只用普通有符号差或只用回绕差|Native，6 周期精度正弦|
|FMAC_IIR_PollingToDMA `1dd5b2d2aa49`|轮询装载后 DMA 输出，半完成和完成回调均置位，ErrorCount=0，全部 115 个 16 位结果与原 ELF 常量相同；另测 FIR 门控、复位、IRQ112 和非破坏读取|Native，直接 I 型 IIR|
|LPTIM_PWM_LSE `f34995140efd`、PWR_SLEEP `5121fea09ad3`|只重编和比对镜像。另用 MMIO 测 LPTIM1 PB2 AF5 上 100 拍周期与两次翻转，不能代替 LSE + Stop 工程|未宣称运行通过|

- `ip/flash_h5.rs`：控制器 0x40022000，密钥 0x04，NSSR/NSCR/NSCCR 分别 0x20/28/30。扇区 8 KiB，两个 Bank 各 128 扇区。期限前无 `FlashOperation`，期限到达后先让 Runtime 提交 CPU 后端和启动别名，再继续调度。测错密钥、重复写、W1C、复位取消和扇区边界。当前四字 80 µs、扇区 2 ms、整 Bank/全片 200 ms 是时序估计，后两种大范围操作未固件验收。OPSR、FW、写保护区、选项字节、EDATA、ECC、断电中断、同 Bank 等待和已翻译指令的在线改写未完整支持；尚未验跨进程保存恢复。
- `chip/h563/retained.rs`：RTC 0x44007800 IRQ2、TAMP 0x44007c00 IRQ4。独立 MMIO 解锁后实测 2024-02-28 23:59:59 到闰日、闹钟挂起和 SCR 清除。`HAL_RTC_SetAlarm_IT` 与 `HAL_RTCEx_SetWakeUpTimer_IT` 函数体未见重新解锁，而 LL 的 `LL_RTC_ALMA_Enable`、`LL_RTC_WAKEUP_Enable` 标明写保护。待核对 RM 和实板 WPR 写序、CR、ALRMAR、WUTR 和回调，不能以函数返回成功为准。TAMP 只覆盖备份寄存器等基础行为；睡眠为普通 WFI，不含 Stop/Standby 时钟重建和保持电源模型。
- LPTIM1–6 使用 CCIPR2 分别选时钟，IRQ 64/70/127/128/129/130。GPDMA 两边绑定 1/2/3/5/6 的 UE 请求 104/107/129/132/135。修正旧 7 位直接写和链表加载掩码，按是否接入高编号请求启用第 8 位；实测 135 不再读回 7。尚未验证逐路 DMA 波形。FDCAN1/2 控制页 0x4000A400/A800，消息 RAM 0x4000AC00/AF50 各 0x350 字节；两路 HSE 内部回环在默认策略下均测 FIFO0、IRQ39/109、确认和清旗，未测真实收发器、仲裁、错误限制、跨节点时序和共享分频器。
- RNG 数据源不具安全性，按 40 个分频后时钟/字估计，未建模完整健康检查。CORDIC 使用整数旋转、每精度周期四次迭代，仅圆周正余弦；未建模所有格式、流水线及空读等待。FMAC 在 256 字内部空间管理输入、系数和历史，乘积逐项算术右移 8 位再累加；Q15 舍入与饱和的实板极值待核对，当前每个输出按抽头数加一拍估计。请求号分别为 114/115 和 116/117。

本版 `target/retain/`：`frozen.sha256` 冻结源和测试，`bins.sha256` 核对上述 11 份独立目录重复编译的 BIN；不等同于调试 ELF 一致。`suite.log` 全特性工作区 **434 通过、0 失败、38 忽略**；`qualified.log` **134 通过、0 失败、0 忽略**，宿主 179.04 s。前者的 36 个 H563 忽略测试均在后者找到通过项，剩下两个 S3 仍缺外部资源。两个集合有重合，且包含负例、实验和公共 IP 测试，不是工程总数。`compare.log` 中五份裸机/RTOS 探针逐一比较 Native 与真实 Chromium WASM 的 PC、RAM 结果区、执行数、位置和仿真时间。旧五例、S3 GDB、U585 SPI DMA 整帧、外部 Part 断线、MCP、UART 重放和 CLI 双端回归通过。格式检查通过；前端 0 错误 0 警告；Clippy 非 `-D warnings`，含延迟构造、分块迭代等建议。未做任何实板对照。

### 前四批：系统控制、低功耗、CAN 和 USB（本版）

系统外设由 kernel 按 RCC 门控及事件期限推进；RAMCFG 在完成时更新实际 SRAM，DMA 检查页写保护。备份 SRAM 和日历按电源域处理，区分 WFI 停钟恢复与 Standby 复位。Flash 沿用程序存储提交接口。CAN 由板级总线仲裁，控制器维护本地 FIFO、错误和中断。USB 使用独立 DRD FS 和 PMA，沿用 FrameInput 的 USB 主机事务；CDC、HID、MSC 在固件中实现，控制器不合成描述符或类响应。先测未实现路径，再以原版工程、裸机和断连反例验证。

#### 固件和对端

本次核对 H563 的 CMSIS、DFP 2.3.1 / SVD 1.8、CubeH5 v1.6.0 的 DTS、RAMCFG、RCC、PWR、FDCAN 和 USB 驱动。另用 [TinyUSB 0.18.0](https://github.com/hathach/tinyusb/tree/86ad6e56c1700e85f1c5678607a762cfe3aa2f47)（MIT）的两个设备例和 STM32 FSDEV 驱动。只添加 `tests/h563/usb_board.c` 板级初始化，未改上游应用、描述符、类驱动或 MSC 内存盘。以下均为模拟执行；BIN 列为 SHA-256 前缀，第三方源码与构建物留在忽略目录。

|固件 / BIN|实际结果|范围|
|---|---|---|
|DTS_GetTemperature `101511c557cd`|原 HAL 从标定寄存器和采样计数计算出 30 °C。另测测量中断及清除|Native，虚拟标定点，不是实测温度|
|RAMCFG_WriteProtection `ffd511b88f5e`|原例在初始填充后的比较失败。64 页各有 128 B 正确，剩余 896 B 为零，首个差异位于页内偏移 128。BRC 为零；传输事件模式不增加重复次数。未替固件补拷贝|Native 负例，未进入原工程的写保护阶段|
|RCC_CRS_Synchronization_Polling `63b60df2f3ea`、IT `f534a6e330b9`|两份镜像复编一致；另测无参考超时、外部 SOF 同步以及 IRQ75|不计为两份官方工程通过|
|deep `3831adfc5a05`|SRAM2 非零哨兵经密钥擦除后为零；第一次 RTC 唤醒从 Stop 返回，STOPF=1、SWS=CSI；第二次从 Standby 重启，SBF=1、备份 SRAM 及 TAMP 标记保留，主 SRAM 哨兵清零。22301 条指令，结束位置 226287，仿真 6.409875 ms|自编 GCC，Native 与 Chromium WASM 一致|
|hid_generic_inout `b7b4f51378c4`|18 B 设备、41 B 配置描述符；设置地址和配置、64 B HID 回传、复位后无旧包，15 个主机事务|TinyUSB，双端|
|cdc_msc `1ca27560135a`|18 B 设备、98 B 配置描述符；11 B CDC 二进制回传。MSC 在固件 RAM 盘 LBA 12 完成 512 B WRITE(10) 和 READ(10)，核对数据及两次 CSW。共 36 个主机事务；Rust 测试另查 READ CAPACITY(10)|TinyUSB，双端，非真实磁盘|

#### 行为边界和复现入口

- **系统控制**：`ip/h5_control.rs` 处理 SBS 0x44000400、RAMCFG 0x40026000、CRS 0x40006000、VREFBUF 0x44007400、DTS 0x40008C00、DCACHE1 0x40031400。补偿、参考电压、温度及维护命令通过事件完成。独立 DMA 正反例检查 SRAM2 的 1 KiB 页保护，包括两组 WPR 的边界；不能据此断言 ECC 已实现。DCACHE 测的是维护控制和 IRQ105，不模拟缓存行。模拟稳定时间、物理参考电压和真实缓存一致性待板测。
- **Flash 与电源**：另测 FW 在擦除区提交部分四字、未填字节为 FF；短介质拒绝，完整介质传给新 Runtime 后逐字节读回。不是跨进程文件持久化测试。`deep` 验证的是 RTC + WFI 的指定路径；主 SRAM 掉电用确定性清零表示，不代表硅片上电值。其他唤醒源、各块 Stop 断电选择、备份域全部访问限制和震荡器恢复时序未全验。RTC_Alarm 的 WPR 分歧仍保留。
- **CAN**：显式调用 `Machine::connect_fdcan_bus` 接入同一时间域的控制器；未接节点不自动 ACK。`chip/h563_four.rs` 验证两种提交顺序下 0x101 先于 0x622，同一仲裁字段的两个发送者不能互相 ACK；静默接收、失败重试与恢复也有反例。仅为共享帧级总线，非两块整板或真实收发器。帧长、冲突错误码和位时序为近似，仍需核对 FD 数据段速率、位填充、完整错误计数和 Bus-Off 恢复。官方 FDCAN_Loopback 的 PLL1Q 限制未解除。
- **USB**：`ip/usb_drd.rs` 使用 0x40016000 控制页、0x40016400 起的 2 KiB PMA 及 IRQ74。`input` 的 `kind=usb_host`、`component=usb`、`transaction=reset/setup/in/out/sof` 由外部主机发起，帧号用 `number`；重放记录内部使用 `op`。从 `step_slice` 的 `usb_in` 取端点、逻辑位置和十六进制数据，空字符串为零长包。`tests/h563/compare.mjs` 从固件返回的配置描述符解析端点，并比较双端每次事务和 CPU 检查点。另测发送中改写 PMA、复位取消、外部 SOF 驱动 CRS。设备模式不等于 MCU 主机模式；未实现完整握手错误、等时/双缓冲、角色切换和差分线电气行为。

#### 同版验收

`target/four/frozen.sha256` 对应源码和测试输入，`images.sha256` 对应本轮 7 份复编一致的 BIN。`suite.log`：全特性工作区 **445 通过、0 失败、44 忽略**。`qualified.log`：专项 **151 通过、0 失败、0 忽略**，宿主耗时 190.78 秒，含前述 42 个 H563 忽略项；剩下 2 个 S3 测试缺外部测量和镜像。两组有重合且含预期失败场景，不相加，不按官方工程数统计。`compare.log`、`parts.log`、`spi-dma-regression.log`、`test-native-board.log`、`test-mcp.log`、`test-uart-frames.log`、`cli-{native,wasm}.log` 分别记录双端、旧目标和产品接口回归。前端检查 0 错误 0 警告；Clippy 未启用 `-D warnings`，仍有建议。未连接实板、未进行硬件校准。

## 2026-12-28 首次实板只读对照（非同固件）

WSL2 上 STLINK-V3 `0483:374e`，固件 V3J17M11、板号 `0878`（[NUCLEO-H563ZI 对照](https://github.com/pyocd/pyOCD/blob/main/pyocd/board/board_ids.py)），探针报告目标电压约 3.29 V。未核 PCB 丝印版次。仅使用 Debug 接口，未打开串口、未停核、未复位、未读取应用镜像、未写目标内存或修改系统配置。第一次 AP0 读 CPUID 返回 ST-LINK 状态 0x18；核对 [ST OpenOCD H5 配置](https://github.com/STMicroelectronics/OpenOCD/blob/openocd-cubeide-r6/tcl/target/stm32h5x.cfg) 后选择 CPU 所在 AP1。SWD DPIDR `0x6ba02477`、AP1 IDR `0x84770001`，每次读后检查传输状态，退出后探针恢复原模式。

两次独立 AP1 采集（北京时间 22:07、22:08）下面的 11 个字均稳定。板上原程序未识别；仿真仅借 `GPIO_EXTI` ELF 建立 H563 会话，执行一条指令结算初始事件，随后在同一位置两次 `inspect/peek`，PC、位置和执行计数未变。Native 与真实 Chromium WASM 逐项相同。只对照静态标识与能力，不用运行中配置推断复位值。

|检查项|实板|BoardEcho Native / Chromium|
|---|---|---|
|DBGMCU_IDCODE、容量与封装|`10076484`、`00040800`|一致；Rev X、2048 KiB、LQFP144 非 Q|
|MPU_TYPE、ICTR|`00000800`、`00000004`|一致；不证明每条 IRQ 连接正确|
|CPUID|`410fd214`（M33 r0p4）|`410fd210`（r0p0）|
|SYST_CALIB|`001003e8`|`40000000`；这不是 SYST_LOAD|
|MVFR0/1/2|`10110021`、`11000011`、`00000040`|均为 SCS peek 不支持|
|PFR0/1|`00000030`、`00000200`|均为 SCS peek 不支持|

现场状态（不作跨端等价判据）：VTOR `08000000`，两次 CFSR/HFSR 均为零。RCC_CFGR1/2 `1b/0`、PLL1CFGR/DIVR/FRACR `0001011a/0101027c/0`，按 CSI 标称 4 MHz、M=1、N=125、P=2 推算 HCLK 250 MHz，非仪器测频。PLL1QEN=0 不能判定运行时能否开启。SysTick LOAD=249999，VAL 两轮各 40 个不同值；未读有副作用的 CTRL，不能由此确认中断频率。第二轮 PD8/PD9 均为 AF7；USART3 选 HSI、PRESC=0、BRR=556、CR1=0x2d、CR2=0，约 115200 8N1，未验证收发。

本机留存 `target/hil/swd{2,3}.jsonl`、`compare.json`；`node target/hil/id.mjs` 只使用本地观测文件重跑双端对照，不接触实板。Native / WASM / 仿真 ELF 的 SHA-256 前缀分别为 `a638a26d98f2`、`3af8dc6b314f`、`209a27dd0598`。未修改模型，先保留差异。后续同固件测试需单独授权停机、复位与加载范围。

### 偏差及待办

- HSI/HSE/CSI、HSI48、LSE、VOS 的启稳延迟部分为估算。VOS 为 256 HCLK 位置，无真实模拟爬升；PLL 输入范围、在途改频、滞后、超频/电压互锁仍待核。FLASH 支持本会话主区擦写与系统复位保留；未模拟同 Bank 取指阻塞和跨会话非易失介质的所有场景。ICACHE 沿用功能模型。部分复位值未经实板确认，CPUID 和 SysTick 校准差异见上文，UID 不是厂商序列号。
- Core 分区建图不等于独立安全、低功耗保持或 ECC 策略。备份 SRAM 已验指定 Standby 保持路径，DMA 不可达。SBS、RAMCFG 仍有未建模寄存器。启动仍记录浮空 LED、未建模 PWR_UCPDR、FlashTimingApproximation、ICACHE 及 EXTI 存值边界等软警告；请检查 `Machine::soft_warnings` 和故障历史，不能把警告数当作准确性指标。
- 新调度、验证方法和实板计划见 [公共 DMA 时序记录](stm32-dma-timing.md)。GPDMA1/2 已挂接 UART、SPI、I²C、部分 TIM/LPTIM、ADC1/2、DAC1 CH1/2、CORDIC、FMAC 请求。不能由一个工程推断全部触发和描述符功能。CPU 与 DMA 的精确总线争用尚未建模。
- 引脚 USART：USART1 PA9/10、PB6/7 AF7 及 PB14/15 AF4；USART2 PA2/3、PD5/6 AF7；USART3 PB10、PC10、PD8 TX 及 PC4/11、PD9 RX AF7。按 HAL/LL、CMSIS、SVD 与封装交集核对，FIFO 深度 8。CCIPR1 时钟选择 PCLK、PLL2Q、PLL3Q、HSI、CSI、LSE。TXE 表示缓冲可写，TC 在最后停止位末尾；TXFIFO/RXFIFO 阈值、RX 投票、ORE/FE、断线、W1C 和非破坏 peek 有测试。TEACK/REACK 仍为功能级，帧内波特率调整、分数停止位接收、9 位控制台显示、半双工、RTS/CTS、LIN 和智能卡等未完整验证或未实现。仍需 RM0481 全文、实板核对。

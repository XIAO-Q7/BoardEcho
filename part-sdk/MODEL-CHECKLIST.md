# BoardEcho · 外接器件验收记录 / Part validation worksheet

复制后每个型号、版本和模式各填一份。空白不代表通过。 / Copy per part revision and mode. Blank does not mean passed.

## 1. 范围与依据 / Scope and sources

- 型号、模块/板版本、接口、驱动版本 / Part, module/board revision, interface, driver:
- 用户能完成的操作与不支持项 / Supported scenario and exclusions:
- 厂商、手册编号、修订、页码、勘误、链接 / Vendor, document ID, revision, pages, errata, URL:
- 证据类型：手册规定、测得、假设 / Basis: specified, measured or assumed:

|编号 ID|初态 Initial state|引脚/命令 Trigger|结果 Response|期限及来源 Deadline & source|反例 Negative control|
|---|---|---|---|---|---|
| | | | | | |

## 2. 模型与检查 / Implementation checks

- [ ] 实例隔离、上电、软复位、掉电约定 / Independent instances, power-up, soft reset and power loss defined
- [ ] 总线边沿、地址、片选、释放、应答 / Edges, address, chip select, release and ACK checked where applicable
- [ ] 忙态、超时、取消、错误后恢复 / Busy, timeout, cancellation and recovery checked
- [ ] 虚拟时间到期前后与中途复位 / Before and after virtual deadlines, including reset during an operation
- [ ] 只读观察、快照恢复、重复运行和不同执行分片 / Passive views, restore, repeat runs and slice sizes
- [ ] 没有替固件计算、按样例特判或使用主机睡眠 / No bypasses, sample shortcuts or host sleeps

## 3. 复跑条件 / Reproduction

- BoardEcho 版本、引擎、主机与工具链 / Version, backend, host and toolchain:
- 固件、模块、接线、用例的 SHA-256 / SHA-256 of image, module, wiring and case:
- 可复跑命令、输入时间表与判据 / Commands, stimulus schedule and assertions:
- 板型、引脚、上拉、供电、时钟、总线速率、启动与复位范围 / Target, pins, pull-ups, supply, clocks, bus speed, startup and reset scope:
- 仪器、采样率、触发边沿和分辨率 / Instrument, sample rate, trigger edge and resolution:

## 4. 先定时序判据 / Set acceptance criteria before measuring

- 起点与终点、时基和单位 / Start and end events, timebase and units:
- 手册最小/典型/最大值和条件，模型选值及理由 / Spec min/typ/max, conditions, selected value and rationale:
- 绝对/相对容差、依据、采样和轮询误差 / Absolute and relative tolerances, rationale, sampling and polling uncertainty:
- 固件可见的等待、重试次数、超时分支 / Driver-visible wait, retries and timeout path:
- 校准条件及留出的独立复测条件 / Calibration and held-out configurations:

## 5. 每一轮单独记录 / Record each run separately

先跑正常、断线或错地址、忙时读取、复位与恢复。实物至少两轮独立复位。未上板写未测，不填零。 / Test normal wiring, a missing signal or wrong address, reads while busy, reset and recovery. Use at least two independent hardware resets. Mark missing hardware data untested, not zero.

|用例/轮次 Case/run|输入 Input|预期 Expected|WASM|Native|实物 Hardware|延时或区间及单位 Delay/range & units|首个差异/证据 First divergence/trace|结论 Verdict|
|---|---|---|---|---|---|---|---|---|
| | | | | | | | | |

每行选择：实板一致 / 存在差异 / 条件不符 / 实物未测。 / Choose per row: matched / different / inconclusive / hardware untested.

## 6. 运行成本另计 / Host cost, separate from device time

同机、同固件、同输入和虚拟窗口，说明是否计入启动与采集；单列冷启动，预热后各版交替至少五次。 / Same host, image, inputs and virtual window. Specify included startup and capture costs. Report cold starts separately, then alternate at least five warm runs per build.

|版本/引擎 Build/backend|窗口 Virtual s|墙钟各轮 Wall s|中位/最慢 Median/max|倍率 Virtual/wall|事件数 Events|峰值内存 Peak memory|输出等价 Output parity|
|---|---|---|---|---|---|---|---|
| | | | | | | | |

## 7. 交付 / Handoff

- [ ] 新环境重做正常和失败结果 / Clean reproduction of success and failure
- [ ] 构建方法、依赖、许可、可分享的模块与固件或获取方式 / Build steps, dependencies, licences and shareable artefacts or retrieval instructions
- [ ] 保留失败和局限，移除敏感内容、私有固件与板卡标识 / Keep failures and limits; exclude secrets, private images and device identifiers
- [ ] 仅仿真时保留未实测标记 / Keep untested status for simulation-only results

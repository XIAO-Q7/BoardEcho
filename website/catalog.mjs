import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { shell, text, product } from './pages.mjs';
import { records } from './data/records.mjs';
const json = (file) => JSON.parse(readFileSync(new URL('./data/' + file + '.json', import.meta.url), 'utf8'));
const inventory = json('instances'),
  samples = json('sample-report');
const boards = { stm32f429zi: 'F429', stm32u585ci: 'U585', stm32f407vg: 'F407VG', esp32s3: 'S3' };
const escape = (s) =>
  String(s)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
function table(title, fields, rows) {
  return `<div class="table-scroll" role="region" tabindex="0" aria-label="${escape(title)}"><table><caption>${title}</caption><thead><tr>${fields.map((f) => `<th scope="col">${f}</th>`).join('')}</tr></thead><tbody>${rows.map((row) => `<tr>${row.map((v, i) => (i ? `<td data-label="${escape(fields[i])}">${v}</td>` : `<th scope="row">${v}</th>`)).join('')}</tr>`).join('')}</tbody></table></div>`;
}
function boardTables(t) {
  const targets = [
    [
      'NUCLEO-F429ZI · STM32F429ZI',
      'Cortex-M4',
      '2 MiB / 192 KiB',
      t(
        '内置 · 支持 ELF / HEX / BIN；暂不支持完整 FMC / SDRAM。',
        'Built in · ELF / HEX / BIN. No full FMC / SDRAM.',
      ),
    ],
    [
      'STM32U585CI',
      'Cortex-M33',
      '2 MiB / 768 KiB',
      t(
        '内置 · 附参考接线；KEY 为低电平有效，串口按字节观测。',
        'Built in · reference wiring. Active-low KEY; byte-level UART.',
      ),
    ],
    [
      'ESP32-S3',
      'Xtensa LX7',
      '4 MiB / 512 KiB',
      t(
        '内置 · 示例采用 40 MHz RAM 下载启动；若需 Flash 启动请自备匹配 ROM，Flash 容量可配。',
        'Built in · samples boot via 40 MHz RAM download. Flash boot needs your own matching ROM; Flash size is configurable.',
      ),
    ],
    [
      'STM32F407VG Discovery',
      'Cortex-M4',
      '1 MiB / 128 KiB',
      t('芯片包 · 基于 F429 裁剪，另含 64 KiB CCM。', 'Chip pack · trimmed from F429, plus 64 KiB CCM.'),
    ],
    [
      'ESP32-S3-WROOM',
      'Xtensa LX7',
      'N8R2 / N16R8 / N16R16',
      t('芯片包 · 另提供 DevKitC-1 N16R8 参考接线。', 'Chip pack · DevKitC-1 N16R8 wiring also available.'),
    ],
  ];
  const models = Object.keys(boards).slice(0, 3);
  const kinds = [...new Set(models.flatMap((id) => Object.keys(inventory[id])))]
    .filter((k) => k !== 'registers')
    .sort();
  const groups = (k) => [
    k === 'registers' ? t('占位寄存器', 'Stub registers') : k.toUpperCase(),
    ...models.map((id) => (inventory[id][k] || []).map((x) => escape(x.toUpperCase())).join(', ') || '—'),
  ];
  return (
    table(
      t('板型和启动方式', 'Targets and boot modes'),
      [
        t('目标', 'Target'),
        'CPU',
        t('默认 Flash / 主 RAM', 'Default Flash / main RAM'),
        t('用法与限制', 'Use and limits'),
      ],
      targets,
    ) +
    `<p>${t('表中容量为默认模型配置，不含 CCM 等额外存储区。芯片包需单独导入。', 'Capacities reflect the default model configuration and exclude extra banks such as CCM. Chip packs are imported separately.')} <a href="support.html#packs">${t('查看导入方法', 'How to import a pack')}</a></p>` +
    `<h2 id="peripherals">${t('片内外设', 'On-chip peripherals')}</h2><p>${t('按芯片模型列出已建模的外设实例。“—”表示该芯片没有或暂未列入。末行是占位寄存器，只保存写入值，不模拟真实外设行为；等待硬件置位的程序仍可能卡住。其余已列出的外设也可能只覆盖部分工作模式。', 'Peripherals modelled for each target. A dash means not present or not listed yet. The stub registers in the last row store written values without simulating hardware behavior. Firmware waiting for a hardware flag may still stall. Named peripherals may also cover only a subset of datasheet modes.')}</p>` +
    table(
      t('STM32 实例索引', 'STM32 instance index'),
      [t('类型', 'Type'), 'F429ZI', 'U585CI', 'F407VG'],
      [...kinds.map(groups), groups('registers')],
    ) +
    table(
      t('ESP32-S3 模型范围', 'ESP32-S3 model coverage'),
      [t('类别', 'Group'), t('模型与已知限制', 'Models and limits')],
      [
        [t('引脚与计时', 'Pins and timing'), 'GPIO Matrix · SYSTIMER · TIMG · LEDC · MCPWM · PCNT · RMT'],
        [t('串行与 DMA', 'Serial and DMA'), 'UART0/1/2 · GP-SPI · I²C · I²S · GDMA · UHCI · LCD_CAM · SDMMC'],
        [
          t('通信', 'Communication'),
          t(
            'TWAI、USB Serial/JTAG、USB OTG、可选 OpenETH；暂不支持完整 USB 主机枚举和 Wi-Fi / BLE。',
            'TWAI, USB Serial/JTAG, USB OTG and optional OpenETH. No full USB host enumeration or Wi-Fi / BLE.',
          ),
        ],
        [
          t('系统与采样', 'System and sensing'),
          t(
            '时钟、中断、看门狗、RTC、ULP、ADC、触摸；暂不提供类似 STM32 的 ADC 信号发生器直连入口。',
            'Clock, interrupts, watchdog, RTC, ULP, ADC and touch. No direct signal-generator hookup like STM32 ADC.',
          ),
        ],
        [
          t('存储与加密', 'Memory and crypto'),
          'NOR · PSRAM · cache · eFuse · AES · SHA · RSA · HMAC · DS · RNG',
        ],
      ],
    )
  );
}
function devices(t) {
  const core = t('内置', 'Built in'),
    built = t('网页随附', 'Bundled'),
    extra = t('外部示例', 'External example');
  return (
    table(
      t('板外器件与信号源', 'External devices and sources'),
      [t('器件', 'Device'), t('来源', 'Availability'), t('模型覆盖', 'Model scope')],
      [
        ['LED', core, t('颜色、高低有效、切换计数', 'Colour, polarity and toggle count')],
        [
          t('按键 / 开关', 'Button / switch'),
          core,
          t('瞬时与保持输入、键盘绑定', 'Momentary and latched inputs, key bindings'),
        ],
        [
          t('信号发生器', 'Signal generator'),
          core,
          t(
            '直连 STM32 指定 ADC 引脚，支持五种理想波形（0–3300 mV）',
            'Direct to mapped STM32 ADC pins; five ideal waveforms, 0–3300 mV',
          ),
        ],
        [
          'ST7789',
          core,
          t(
            '支持 SPI 写入与像素窗口显示，不含实体触摸屏',
            'SPI writes and pixel window display; no touch panel',
          ),
        ],
        ['WS2812', core, t('可寻址灯带与灯阵', 'Addressable strips and matrices')],
        ['MPU9250', core, t('I²C 运动传感器与姿态输入', 'I²C motion sensor and tilt input')],
        ['LAN8742A', core, t('RMII PHY 管理和链路状态', 'RMII PHY management and link state')],
        [
          'LCD1602',
          built,
          t(
            'I²C 地址 0x27（PCF8574 + HD44780），支持 4 位写入子集',
            'I²C 0x27 (PCF8574 + HD44780), 4-bit write subset',
          ),
        ],
        [
          'BME280',
          built,
          t(
            'I²C 地址 0x76，支持单次（forced）和连续转换，输出合成温湿度数据',
            'I²C 0x76, forced and continuous modes with synthetic readings',
          ),
        ],
        [
          'SSD1306',
          extra,
          t('I²C 地址 0x3C，支持 128×64 单色页写入', 'I²C 0x3C, 128×64 monochrome page writes'),
        ],
        [
          'W25Q128FV',
          extra,
          t(
            'SPI Mode 0，稀疏页写入，最多保存 16 个已写页',
            'SPI Mode 0, sparse storage for up to 16 written pages',
          ),
        ],
        ['DS3231', extra, t('I²C 地址 0x68，支持虚拟日历和闹钟 1', 'I²C 0x68, virtual calendar and Alarm 1')],
        [
          t('增量编码器 / 脉冲计数器', 'Encoder / pulse counter'),
          extra,
          t('理想数字模型，不模拟机械触点抖动', 'Ideal digital models; no physical contact bounce'),
        ],
      ],
    ) +
    `<p>${t('以上器件均为仿真模型，尚未收集用户实板对照记录。内置器件按所选板型自动筛选，外部示例需单独加载。', 'These parts are simulation models without recorded user hardware comparisons yet. Built-in parts are filtered by target; external examples must be loaded separately.')} <a href="devices.html#limits">${t('查看器件限制', 'Device limits')}</a></p>`
  );
}
function observations(t) {
  const digest = (file) =>
    createHash('sha256')
      .update(readFileSync('packages/web-app/dist/' + file))
      .digest('hex');
  const engine = digest('kernel/core.wasm');
  const measured = Object.entries(samples).map(([id, r]) => {
    if (!/^[a-z0-9-]+$/.test(id) || !Object.hasOwn(boards, r.target)) throw Error('Unexpected sample');
    const current =
      product === r.version &&
      engine === r.engine &&
      digest(`samples/${id}.circuit.json`) === r.wiring &&
      digest(`samples/${id}.elf`) === r.sha256;
    const complete = r.position === 1000000 && !r.faults && ['budget', 'LogicalBudget'].includes(r.stop);
    const metrics = r.displays.map(([, pixels, frames]) =>
      pixels != null
        ? t(`${pixels} 次像素写入`, `${pixels} pixel writes`)
        : t(`${frames} 帧`, `${frames} frames`),
    );
    return [
      `<a data-sample="${id}" href="../lab/?demo=${id}">${id}</a>`,
      boards[r.target],
      `<code title="${escape(r.sha256)}">${escape(r.sha256.slice(0, 12))}</code>`,
      current
        ? [complete ? t('短测正常', 'Short run OK') : t('提前停止', 'Stopped early'), ...metrics].join(' · ')
        : t('构建已变，待复查', 'Build changed; retest needed'),
    ];
  });
  const labels = {
    match: t('实板一致¹', 'Matched¹'),
    partial: t('部分对照', 'Partial'),
    none: t('未测实板', 'Sim only'),
    different: t('存在差异', 'Difference'),
  };
  const results = records.map(([id, target, name, status, cn, en]) => [
    `${escape(name)}<br><small>${id}</small>`,
    target,
    escape(t(cn, en)),
    `<span class="result ${status}">${labels[status]}</span>`,
  ]);
  return `<h2 id="samples">${t('本版内置固件', 'Bundled firmware')}</h2>
 <p>${t('点名称可直接打开实验。下表记录每份固件从复位开始在独立 WASM 实例中的短测结果（STM32 推进 100 万步，ESP32-S3 跑 100 万周期，不加按键输入）。短测正常只说明在这段时间内没有检测到故障或提前停止，不代表全部功能通过；像素写入次数也不等同帧率。', 'Click a firmware name to open its experiment. Each image was tested from reset in a fresh WASM instance with no button input (1 million steps on STM32, 1 million cycles on ESP32-S3). A successful short run means no fault or early stop was detected in that window. It does not verify all features, and pixel writes are not frame rates.')}</p>
 ${table(t('本版短时运行检查', 'Release smoke runs'), [t('固件', 'Firmware'), t('板型', 'Target'), 'SHA-256', t('短测结果', 'Smoke run')], measured)}
 <h2 id="history">${t('其他固件与实板对照', 'Other firmware and hardware comparisons')}</h2>
 <p>${t('下表整理自 2026 年 12 月 14–16 日的实测记录，包含原版固件、裁剪配置对照、复现的故障和已知差异；并非每次发版都会全量重测，同名固件也可能对应不同编译版本。这里只公开实测结论，不分发第三方固件。', 'Observations recorded on 14–16 Dec 2026, covering stock firmware, modified configs, reproduced faults and known differences. These are not all re-run on every release, and identically named images may come from different builds. Only public findings are shown; third-party firmware is not distributed.')}</p>
 <p>${t('标签说明：<strong>实板一致¹</strong>指该项观察现象与真板相同（即使两边触发同一个异常也算一致）；<strong>部分对照</strong>指只在真板上核对了部分现象（如用上下拉切换引脚电平代替实体按键，或调试器暂停抽查）；<strong>未测实板</strong>指仅在仿真中跑过，尚未上真板对照；<strong>存在差异</strong>指仿真与真板存在可复现的偏差。', 'Status guide: <strong>Matched¹</strong> means the observed behavior matched real hardware (including hitting the exact same fault on both sides); <strong>Partial</strong> means only part of the behavior was checked on hardware (such as using pull-ups/pull-downs instead of a physical button, or halted spot checks); <strong>Sim only</strong> means tested in simulation without a hardware comparison yet; <strong>Difference</strong> means a reproducible mismatch against real hardware.')}</p>
 ${table(t('历史实测记录', 'Recorded test results'), [t('固件 / 实验', 'Firmware / test'), t('板型', 'Target'), t('观察结果与说明', 'Observation and notes'), t('实板对照', 'Hardware')], results)}`;
}
export function matrix(lang) {
  const t = text(lang);
  const title = t('板型、外设与支持清单', 'Boards, peripherals and support matrix');
  const desc = t(
    '先找到你的芯片型号，再核对程序用到的片内外设和板外器件。下方实测记录只代表对应固件的观察结果，不代表整个芯片系列的所有功能都已覆盖。',
    'Start with your chip, then check the on-chip peripherals and external parts your firmware uses. Test results apply only to the specific case shown, not to an entire chip family.',
  );
  return shell(
    lang,
    'matrix',
    title,
    desc,
    `<article class="catalog"><div class="eyebrow">BoardEcho · v${product}</div><h1>${title}</h1><p>${desc}</p>
 <nav>${[
   ['targets', '板型', 'Boards'],
   ['peripherals', '片内外设', 'Peripherals'],
   ['devices', '板外器件', 'Devices'],
   ['samples', '内置固件', 'Samples'],
   ['history', '历史结果', 'Test results'],
 ]
   .map(([id, cn, en]) => `<a href="#${id}">${t(cn, en)}</a>`)
   .join('')}</nav>
 <div class="filters"><label>${t('筛选所有表格', 'Filter all tables')}<input type="search" id="catalog-filter" placeholder="BME280, F429, Zephyr…"></label><output id="catalog-count" aria-live="polite"></output><button id="catalog-clear" type="button">${t('清除', 'Clear')}</button></div>
 <h2 id="targets">${t('选择开发板', 'Choose a board')}</h2>${boardTables(t)}<h2 id="devices">${t('器件库与扩展', 'Parts and extensions')}</h2>${devices(t)}${observations(t)}
 <p><a href="community.html#feedback">${t('结果不一样？告诉我们如何复现。', 'Different result? Tell us how to reproduce it.')}</a></p></article>`,
  );
}

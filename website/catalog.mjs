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
      t('内置 · ELF / HEX / BIN。没有完整 FMC / SDRAM。', 'Built in · ELF / HEX / BIN. No full FMC / SDRAM.'),
    ],
    [
      'STM32U585CI',
      'Cortex-M33',
      '2 MiB / 768 KiB',
      t(
        '内置 · 参考接线。KEY 低有效；串口以字节观察。',
        'Built in · reference wiring. Active-low KEY, byte-level UART.',
      ),
    ],
    [
      'ESP32-S3',
      'Xtensa LX7',
      '4 MiB / 512 KiB',
      t(
        '内置 · 示例使用 40 MHz RAM 下载。Flash 启动需自备匹配 ROM，容量可配置。',
        'Built in · 40 MHz RAM download samples. Flash boot requires your own ROM; capacity is configurable.',
      ),
    ],
    [
      'STM32F407VG Discovery',
      'Cortex-M4',
      '1 MiB / 128 KiB',
      t('扩展配方 · 从 F429 裁剪，另有 64 KiB CCM。', 'Chip pack · F429 subset with 64 KiB additional CCM.'),
    ],
    [
      'ESP32-S3-WROOM',
      'Xtensa LX7',
      'N8R2 / N16R8 / N16R16',
      t('扩展配方 · 另有 DevKitC-1 N16R8 接线。', 'Chip packs · DevKitC-1 N16R8 wiring also available.'),
    ],
  ];
  const models = Object.keys(boards).slice(0, 3);
  const kinds = [...new Set(models.flatMap((id) => Object.keys(inventory[id])))]
    .filter((k) => k !== 'registers')
    .sort();
  const groups = (k) => [
    k === 'registers' ? t('仅存值', 'Storage only') : k.toUpperCase(),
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
    `<p>${t('表中容量是模型配置，未合计其他存储区。扩展配方要单独导入。', 'Capacities describe the model, excluding other banks. Import optional packs separately.')} <a href="support.html#packs">${t('导入方法', 'Import a pack')}</a></p>` +
    `<h2 id="peripherals">${t('片内外设', 'On-chip peripherals')}</h2><p>${t('按目标配置列出实例。破折号表示配置未列出，末行只保留寄存器读写值，不能当作有功能的外设。其余实例也只模拟部分模式。', 'Instances by target configuration. A dash means not listed. The last row stores register values without modelling the device. Named models may implement only some modes.')}</p>` +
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
        [t('串行与搬运', 'I/O and DMA'), 'UART0/1/2 · GP-SPI · I²C · I²S · GDMA · UHCI · LCD_CAM · SDMMC'],
        [
          t('通信', 'Communication'),
          t(
            'TWAI、USB Serial/JTAG、USB OTG、可选 OpenETH。未覆盖完整主机枚举和 Wi-Fi / BLE。',
            'TWAI, USB Serial/JTAG, USB OTG and optional OpenETH. No full host enumeration or Wi-Fi / BLE.',
          ),
        ],
        [
          t('系统与采样', 'System and sensing'),
          t(
            '时钟、中断、看门狗、RTC、ULP、ADC、触摸；不提供 STM32 的 ADC 信号源入口。',
            'Clock, interrupts, watchdog, RTC, ULP, ADC and touch. No STM32-style ADC source connection.',
          ),
        ],
        [
          t('存储与计算', 'Memory and computation'),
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
            'STM32 指定 ADC 脚直连，五种理想波形，0–3300 mV',
            'Five ideal waveforms, 0–3300 mV on mapped STM32 ADC pins',
          ),
        ],
        ['ST7789', core, t('SPI 写入与像素窗口，非实体触摸屏', 'SPI writes and pixel window, not touch')],
        ['WS2812', core, t('可寻址灯带与矩阵', 'Addressable strips and matrices')],
        ['MPU9250', core, t('I²C 运动传感器与姿态输入', 'I²C motion sensor and tilt input')],
        ['LAN8742A', core, t('RMII PHY 管理和链路状态', 'RMII PHY management and link state')],
        [
          'LCD1602',
          built,
          t('0x27，PCF8574 + HD44780，四位写入子集', '0x27, PCF8574 + HD44780, four-bit write subset'),
        ],
        [
          'BME280',
          built,
          t(
            '0x76，强制 / 连续转换，固定合成样本',
            '0x76, forced and continuous modes with synthetic samples',
          ),
        ],
        ['SSD1306', extra, t('0x3C，128×64 单色页写入', '0x3C, 128×64 monochrome page writes')],
        [
          'W25Q128FV',
          extra,
          t('SPI Mode 0，稀疏页编程，最多 16 个写入页', 'SPI Mode 0, sparse storage for 16 written pages'),
        ],
        ['DS3231', extra, t('0x68，虚拟日历和闹钟 1', '0x68, virtual calendar and Alarm 1')],
        [
          t('增量编码器 / 脉冲计数器', 'Encoder / pulse counter'),
          extra,
          t('理想数字器件，不含实际触点抖动', 'Ideal digital models, no physical contact bounce'),
        ],
      ],
    ) +
    `<p>${t('具体型号尚无用户实物验证记录。内置器件按目标筛选；外部示例需要另行加载。', 'Named parts have no recorded user hardware verification. Availability varies by target. Load external modules separately.')} <a href="devices.html#limits">${t('查看器件限制', 'Device limits')}</a></p>`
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
        ? [
            complete ? t('到达观察点', 'Reached checkpoint') : t('提前停止', 'Stopped early'),
            ...metrics,
          ].join(' · ')
        : t('构建已变，待复查', 'Build changed; retest needed'),
    ];
  });
  const labels = {
    match: t('实板一致¹', 'Matched¹'),
    partial: t('部分对照', 'Partial'),
    none: t('未测实板', 'No hardware test'),
    different: t('存在差异', 'Difference'),
  };
  const results = records.map(([id, target, name, status, cn, en]) => [
    `${escape(name)}<br><small>${id}</small>`,
    target,
    escape(t(cn, en)),
    `<span class="result ${status}">${labels[status]}</span>`,
  ]);
  return `<h2 id="samples">${t('本版内置固件', 'Bundled firmware')}</h2>
 <p>${t('点名称可打开实验。每份 ELF 用独立的 WASM 实例，从复位开始不加按键输入，运行到 100 万逻辑位置（S3 为周期）。这是短时运行检查，不代表整套功能验证。像素写入次数不是帧率。', 'Open a sample by name. Each ELF ran from reset in a fresh WASM instance without button input for one million logical positions (cycles on S3). This is a short execution check, not a functional certification. Pixel writes are not frame rates.')}</p>
 ${table(t('本版短时运行', 'Short runs'), [t('固件', 'Firmware'), t('板型', 'Target'), 'SHA-256', t('仿真观察', 'Simulation')], measured)}
 <h2 id="history">${t('其他固件与实板对照', 'Other firmware and hardware comparisons')}</h2>
 <p>${t('下表收录 2026 年 12 月 14–16 日的研发记录，含原版、改配对照、故障和已知差异。它们不是本版全部重测的结果。相同名字的镜像也可能来自不同构建。只展示允许公开的结论，不分发第三方固件。', 'Development observations from 14–16 Dec 2026, including modified controls, faults and differences. These are not all retests of this build. Identically named images may differ. No third-party firmware download is provided.')}</p>
 <p>${t('¹ 实板一致只指该行的观察结果。原程序在两端触发同一个异常，也可以一致。部分对照含弱拉输入、停机读数等条件不完整的情况。', '¹ Matched applies only to the observation listed. The same fault on both sides can match. Partial includes weak pulls, halted reads and other incomplete comparisons.')}</p>
 ${table(t('历史验证记录', 'Historical observations'), [t('固件 / 实验', 'Firmware / test'), t('板型', 'Target'), t('观察结果及限制', 'Observation and limits'), t('实板对照', 'Hardware')], results)}`;
}
export function matrix(lang) {
  const t = text(lang);
  const title = t('板型、外设与固件测试', 'Boards, peripherals and firmware tests');
  const desc = t(
    '先找到你的芯片，再查程序用到的外设。表里列出的是具体模型和实验结果，不代表整个芯片系列都能运行。',
    'Start with the chip, then check the peripherals your firmware uses. Each result applies to the case shown, not to a whole family.',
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

import { board } from './board.mjs';
import { readFileSync } from 'node:fs';
export const product = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')).version;
if (!/^\d+\.\d+\.\d+(?:-(?:alpha|beta|rc)\.\d+)?$/.test(product)) throw Error('Invalid product version');
export const languages = ['zh', 'en'];
export const repo = 'https://github.com/XIAO-Q7/BoardEcho';
export const text = (lang) => (zh, en) => (lang === 'zh' ? zh : en);
export const mark = '<img src="../mark.svg" width="32" height="32" alt="">BoardEcho';
export const arrow =
  '<svg class="arrow" width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M3 12h17m-7-7 7 7-7 7"/></svg>';
export function shell(lang, slug, title, desc, body) {
  const t = text(lang),
    other = t('en', 'zh');
  return `<!doctype html><html lang="${t('zh-CN', 'en')}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${title} · BoardEcho</title><meta name="description" content="${desc}"><link rel="icon" href="../mark.svg"><link rel="stylesheet" href="../site.css">${languages.map((code) => `<link rel="alternate" hreflang="${code}" href="../${code}/${slug}.html">`).join('')}<script defer src="../site.js"></script></head>
<body><a class="skip" href="#main">${t('跳至正文', 'Skip to content')}</a>
<header><nav class="wrap"><a class="logo" href="./">${mark}</a>
<a href="about.html"${slug === 'about' ? ' aria-current="page"' : ''}>${t('介绍', 'About')}</a>
<a href="./#examples">${t('示例', 'Examples')}</a><a href="start.html">${t('手册', 'Manual')}</a><a href="sdk.html">SDK</a><span class="more-links"><a href="matrix.html"${slug === 'matrix' ? ' aria-current="page"' : ''}>${t('支持清单', 'Support matrix')}</a><a href="community.html"${slug === 'community' ? ' aria-current="page"' : ''}>${t('下载与反馈', 'Downloads & feedback')}</a></span><a id="language" lang="${other}" hreflang="${other}" href="../${other}/${slug}.html"><svg width="17" height="17" viewBox="0 0 20 20" stroke="currentColor" fill="none" aria-hidden="true"><circle cx="10" cy="10" r="8"/><ellipse cx="10" cy="10" rx="3.6" ry="8"/><path d="M2 10h16"/></svg>${t('English', '中文')}</a></nav></header>
<main id="main" tabindex="-1" class="wrap">${body}</main>
<footer><div class="wrap"><strong>BoardEcho <span class="site-version">v${product}</span></strong><a href="community.html#feedback">${t('QQ 群', 'QQ group')} 1139768563</a><a href="${repo}">GitHub</a><a href="install.html">${t('安装与部署', 'Install & host')}</a><a href="support.html">${t('常见问题与边界', 'Limits & FAQ')}</a><a href="tools.html">Tool SDK</a><a href="parts.html">Part SDK</a><a href="support.html#notices">${t('许可与署名', 'Licences')}</a><a href="#main">↑ ${t('回到顶部', 'Top')}</a></div></footer></body></html>`;
}
const picks = [
  [
    'f429-imu-tilt-display',
    'STM32F429ZI',
    '让地平线跟着动',
    'Tilt the horizon',
    '拖动 IMU，看看屏幕上的水平线会往哪边偏。',
    'Drag the IMU and watch the horizon on the display.',
    `<circle cx="44" cy="34" r="27" fill="#f3ad65"/><g transform="rotate(-23 44 34)"><path d="M17 34a27 27 0 0 1 54 0" fill="#69b7cf"/><path d="M12 34H76" stroke="#173839" stroke-width="2.5"/></g><path stroke="white" stroke-width="3" d="M25 34h12l7 6 7-6h12"/>`,
  ],
  [
    'u585-st7789-spi-dma',
    'STM32U585CI',
    '用 DMA 刷屏',
    'Drive an LCD with DMA',
    '按住 KEY 切换图案，再去看 SPI1 送出了什么。',
    'Hold KEY to switch patterns. Check what SPI1 sends.',
    `<rect x="9" y="8" width="70" height="52" fill="#254948" rx="5"/>${['#fcdd70', '#ff8149', '#e2605c', '#bd98dd', '#5babe9', '#64d6ac'].map((c, i) => `<path stroke="${c}" stroke-width="9" d="M${21.5 + i * 9} 16v36"/>`).join('')}`,
  ],
  [
    'esp32s3-ram-heartbeat',
    'ESP32-S3',
    '读一条心跳日志',
    'Read a heartbeat',
    '打开串口，等四秒仿真时间。按住 BTN，观察 LED2。',
    'Watch the console for four simulated seconds. Hold BTN to light LED2.',
    `<rect x="6" y="9" width="76" height="50" fill="#173b37" rx="5"/><path stroke="#90e3b6" stroke-width="3" stroke-linejoin="round" fill="none" d="M13 36h14l5-7 6 16 7-25 6 16h22"/>`,
  ],
];
export function home(lang) {
  const t = text(lang);
  const desc = t(
    'BoardEcho 在浏览器里运行 STM32 和 ESP32-S3 固件。接上按键、屏幕或传感器，看看程序怎么响应。',
    'Run STM32 and ESP32-S3 firmware in your browser. Wire up a button, a display or a sensor and see how your code responds.',
  );
  return shell(
    lang,
    'index',
    t('嵌入式仿真平台', 'Embedded simulator'),
    desc,
    `
 <section class="hero"><div class="intro"><div class="eyebrow"><i></i>${t('开源嵌入式仿真平台', 'Open-source simulator')} · v${product}</div>
 <h1>${t('真实固件。<br><em>虚拟硬件。</em>', 'Real firmware.<br><em>Virtual hardware.</em>')}</h1><p>${desc}</p>
 <div class="actions"><a class="primary" id="open-lab" href="../lab/?demo=f429-button-led-uart">${t('打开工作台', 'Open workbench')} ${arrow}</a><a class="secondary" href="community.html#downloads">${t('下载', 'Download')} v${product}</a></div>
 <div class="release-links"><a href="${repo}">${t('GitHub 源码', 'Source on GitHub')}</a><a href="start.html">${t('查看手册', 'Read the manual')}</a></div></div>
 <section id="bench" data-state="loading" aria-label="${t('按键点灯仿真', 'Interactive button and LED')}">
 <div class="controls"><strong>STM32F429ZI</strong><div><button id="drive" aria-pressed="true">${t('按键点灯', 'Button & LED')}</button><button id="noop" aria-pressed="false">${t('空循环', 'No-op')}</button></div></div>
 ${board}
 <div class="meters" aria-live="polite"><span>PC13 <b id="pc">–</b></span><span>PB0 <b id="pb">–</b></span><span>LD1 <b id="led">–</b></span><span>USART1 <b id="uart">–</b></span></div>
 <div class="feedback"><span id="hint" role="status">${t('需要启用 JavaScript。', 'Enable JavaScript to run this demo.')}</span><button id="retry">${t('重试', 'Retry')}</button></div></section></section>
 <section class="overview">
   <h2>${t('BoardEcho 是什么？', 'What is BoardEcho?')}</h2>
   <div><p>${t(
     '一个跑在浏览器里的虚拟硬件实验台。手边没有开发板时，你可以直接加载给芯片编译好的固件、接上虚拟器件，从串口日志和引脚波形里看程序到底做了什么。遇到问题，还能把接线和操作步骤打包发给同事直接复现。',
     'BoardEcho is a virtual hardware workbench in your browser. Even without a board on your desk, load the firmware you built for the chip, wire up virtual peripherals, and inspect serial output and pin waveforms. When something goes wrong, save the wiring and inputs so a teammate can reproduce it directly.',
   )}</p>
   <a href="about.html">${t('了解用途与设计理念', 'Why we built BoardEcho')} ${arrow}</a></div>
 </section>
 <section id="examples"><div class="section-title"><h2>${t('换块板子试试', 'More experiments')}</h2><a href="samples.html">${t('全部示例', 'All examples')} ${arrow}</a></div>
 <div class="picks">${picks.map(([id, chip, cn, en, d, e, art]) => `<a class="pick" href="../lab/?demo=${id}"><svg viewBox="0 0 88 68" width="82" height="63" aria-hidden="true">${art}</svg><div><small>${chip}</small><h3>${t(cn, en)} <span>↗</span></h3><p>${t(d, e)}</p></div></a>`).join('')}</div>
 </section>
 <section class="book"><div><h2>${t('在自己的工程里用', 'Bring your own project')}</h2><p>${t('仿真全程在你本地浏览器里运行，加载本地固件不会上传到任何服务器。', 'Simulation runs entirely in your local browser—opening your own firmware never uploads it to a server.')}</p></div>
 <div>${[
   ['matrix', '查芯片、外设和实测清单', 'Check boards, peripherals and test status'],
   ['community', '下载便携版、示例与 SDK', 'Download portable builds, examples and SDKs'],
   ['firmware', '加载自己编译的 ELF / HEX / BIN', 'Load your own ELF, HEX or BIN'],
   ['signals', '抓取 GPIO 和 SPI / I²C 波形', 'Capture GPIO, SPI and I²C waveforms'],
   ['cli', '用命令行跑自动化回归', 'Run repeatable tests from the CLI'],
   ['sdk', '扩展新器件或工作台面板', 'Build custom devices or workbench panels'],
 ]
   .map(([id, cn, en]) => `<a href="${id}.html">${t(cn, en)}${arrow}</a>`)
   .join('')}</div></section>
 <script type="module" src="../demo.js"></script>`,
  );
}

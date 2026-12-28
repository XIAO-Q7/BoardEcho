import { shell, text, product, repo } from './pages.mjs';
const release = `${repo}/releases/tag/v${product}`;
const downloads = `${repo}/releases/download/v${product}`;
const archive = (suffix) => `${downloads}/BoardEcho-v${product}-${suffix}`;
const platforms = [
  ['Windows x64', 'Windows-x64.zip', 'BoardEcho.cmd'],
  ['macOS ARM64', 'macOS-arm64.tar.gz', './BoardEcho'],
  ['Linux x64', 'Linux-x64.tar.gz', './BoardEcho'],
  ['Linux ARM64', 'Linux-arm64.tar.gz', './BoardEcho'],
];
export function community(lang) {
  const t = text(lang);
  const title = t('下载与反馈', 'Downloads & feedback');
  const desc = t(
    '直接在浏览器里试跑固件，无需安装。要用原生引擎、命令行或本地工程目录，下载适合你电脑的便携版。',
    'Try firmware in your browser without installing anything. For the native engine, command line or a local project folder, download a portable build below.',
  );
  return shell(
    lang,
    'community',
    title,
    desc,
    `<article class="community">
 <div class="eyebrow">BoardEcho · v${product} · ${t('开源', 'Open source')}</div>
 <h1>${title}</h1><p>${desc}</p>
 <div class="actions"><a class="primary" href="../lab/">${t('打开在线工作台', 'Launch workbench')}</a><a class="secondary" href="${repo}">${t('GitHub 源码', 'Source on GitHub')}</a></div>
 <h2 id="downloads">${t('下载便携版', 'Portable builds')} · v${product}</h2>
 <p>${t('只需下载一个包，已含网页界面和仿真引擎。Mac 版适用于 Apple 芯片。', 'Choose one archive. Each includes the web interface and simulation engine. The Mac build is for Apple silicon.')}</p>
 <div class="platforms">${platforms.map(([name, file, launcher]) => `<a href="${archive(file)}"><strong>${name}</strong><span aria-hidden="true">↓</span><code>${file.endsWith('.zip') ? 'ZIP' : 'TAR.GZ'} · ${launcher}</code></a>`).join('')}</div>
 <p>${t('解压并运行上面标出的启动文件，然后用浏览器打开终端显示的本机地址。', 'Extract the archive, run the launcher shown above, then open the local URL printed in the terminal.')} <a href="install.html#portable">${t('启动指南', 'Setup guide')}</a></p>
 <p><a href="${release}">${t('发行说明与全部文件', 'Release notes and all files')}</a> · <a href="${downloads}/SHA256SUMS">SHA256SUMS</a> · <a href="matrix.html">${t('支持清单', 'Support matrix')}</a></p>
 <h2 id="tools">${t('自行部署和开发扩展', 'Self-hosting and extensions')}</h2>
 <p><a href="${archive('Web.zip')}">Web.zip</a> — ${t('在自己的静态服务器上部署工作台。', 'Host the workbench on your own static server.')} <a href="install.html#static">${t('部署指南', 'Hosting guide')}</a></p>
 <p><a href="${archive('VSCode.vsix')}">VS Code ${t('扩展', 'extension')} (.vsix)</a> · <a href="${archive('Examples.zip')}">${t('固件和电路示例', 'Firmware and circuit examples')}</a> · <a href="${archive('Part-SDK.zip')}">Part SDK</a> · <a href="${archive('Tool-SDK.zip')}">Tool SDK</a></p>
 <h2 id="github">${t('开源与贡献', 'Source and contributions')}</h2>
 <p><a href="${repo}">GitHub · XIAO-Q7/BoardEcho</a> — ${t('欢迎提交修复、器件模型和示例。自有代码采用 Apache-2.0，原创文档采用 CC BY 4.0。', 'Contributions are welcome, from fixes to new device models and examples. Original code is licensed under Apache-2.0 and original documentation under CC BY 4.0.')} <a href="support.html#notices">${t('许可与署名', 'Licences and credits')}</a></p>
 <h2 id="feedback">${t('问题反馈与交流', 'Feedback & support')}</h2>
 <p><a href="${repo}/issues/new/choose">${t('在 GitHub 提交问题或建议', 'Report a bug or request a feature on GitHub')}</a>${t('，也可以加入 QQ 群交流。', ', or join the QQ group below.')}</p>
 <div class="group-id"><span>${t('QQ 交流群', 'QQ group')} <strong>1139768563</strong></span><button type="button" id="copy-qq" class="secondary" hidden>${t('复制群号', 'Copy number')}</button><span id="copy-status" role="status"></span></div>
 <p>${t('在 QQ 中选择「找群」，输入上面的群号即可加入。如果仿真结果和预期不一样，反馈时顺手带上这几条信息，能帮我们更快定位：', 'Search the number above in QQ Groups to join. If the simulator behaves differently from what you expect, sharing these details helps us track it down fast:')}</p>
 <p class="point"><span>·</span>${t('开发板型号、浏览器版本，以及固件来源或编译工具链。', 'Target board, browser version, and how the firmware was built.')}</p>
 <p class="point"><span>·</span>${t('外设接线和最短复现步骤，分别写清“预期现象”和“实际现象”。', 'Your wiring and shortest repro steps, noting what you expected vs. what actually happened.')}</p>
 <p class="point"><span>·</span>${t('一小段串口日志或引脚波形截图——通常比打包整个工程目录更管用。', 'A short serial log or pin waveform capture—usually much faster to debug than a full project archive.')}</p>
 <p class="note">${t('发群里或提 Issue 前请留意：不要把带访问令牌的本地地址、私有固件或 Flash 文件直接发到群里，日志和截图里有敏感信息也请先脱敏。', 'Quick privacy reminder: never post local bridge URLs with access tokens, proprietary firmware, or Flash dumps in the group or an issue, and redact any sensitive details from logs and screenshots.')}</p>
 <h2 id="samples">${t('单独下载示例文件', 'Individual sample files')}</h2>
 <p class="point"><span>·</span><a download href="../lab/samples/f429-button-led-uart.elf">F429 · ${t('按键点灯固件', 'Button & LED firmware')} (.elf)</a> — ${t('首页交互示例对应的 STM32F429ZI 固件，适合用来体验本地加载 ELF。', 'The STM32F429ZI firmware from the home page demo, handy for testing local ELF loading.')}</p>
 <p class="point"><span>·</span><a download href="../kit/examples/automation/button.json">${t('自动化测试用例', 'Automation test case')} (.json)</a> — ${t('配合上方固件使用，演示自动按键输入和结果断言。', 'Pairs with the firmware above to show automated button input and assertions.')}</p>
 <p class="point"><span>·</span><a href="parts.html#files">${t('编码器器件示例', 'Rotary encoder part kit')}</a> — ${t('用 Part SDK 练习接线，对比正常、反接和断线时的串口输出。', 'Use the Part SDK to compare serial output with normal, swapped and disconnected encoder wires.')}</p>
 <p class="point"><span>·</span><a download href="../kit/examples/plugins/session-meter.mjs">Session Meter (.mjs)</a> — ${t('Tool SDK 最小插件示例，加载后可在工作台新增一个实时统计面板。', 'A minimal Tool SDK plugin that adds a live stats panel to the workbench.')}</p>
 </article>`,
  );
}

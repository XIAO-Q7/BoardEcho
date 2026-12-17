import { shell, text, product } from './pages.mjs';
const repo = 'https://github.com/XIAO-Q7/BoardEcho';
export function community(lang) {
  const t = text(lang);
  const title = t('在线试用与反馈', 'Preview and feedback');
  const desc = t(
    '目前开放的是网页在线预览版。你可以直接打开工作台跑实验、下载配套示例文件，或者进群交流和反馈问题。',
    'BoardEcho is currently in browser preview. Try the workbench online, grab the sample files from the manual, or join the group to share feedback.',
  );
  return shell(
    lang,
    'community',
    title,
    desc,
    `<article class="community">
 <div class="eyebrow">BoardEcho · v${product} · ${t('在线预览', 'Preview')}</div>
 <h1>${title}</h1><p>${desc}</p>
 <div class="actions"><a class="primary" href="../lab/">${t('打开在线工作台', 'Launch workbench')}</a><a class="secondary" href="matrix.html">${t('查看支持清单', 'Support matrix')}</a></div>
 <h2 id="feedback">${t('问题反馈与交流', 'Feedback & support')}</h2>
 <div class="group-id"><span>${t('QQ 交流群', 'QQ group')} <strong>1139768563</strong></span><button type="button" id="copy-qq" class="secondary" hidden>${t('复制群号', 'Copy number')}</button><span id="copy-status" role="status"></span></div>
 <p>${t('在 QQ 中选择「找群」，输入上面的群号即可加入。如果仿真结果和预期不一样，反馈时顺手带上这几条信息，能帮我们更快定位：', 'Search the number above in QQ Groups to join. If the simulator behaves differently from what you expect, sharing these details helps us track it down fast:')}</p>
 <p class="point"><span>·</span>${t('开发板型号、浏览器版本，以及固件来源或编译工具链。', 'Target board, browser version, and how the firmware was built.')}</p>
 <p class="point"><span>·</span>${t('外设接线和最短复现步骤，分别写清“预期现象”和“实际现象”。', 'Your wiring and shortest repro steps, noting what you expected vs. what actually happened.')}</p>
 <p class="point"><span>·</span>${t('一小段串口日志或引脚波形截图——通常比打包整个工程目录更管用。', 'A short serial log or pin waveform capture—usually much faster to debug than a full project archive.')}</p>
 <p class="note">${t('发群里或提 Issue 前请留意：不要把带访问令牌的本地地址、私有固件或 Flash 文件直接发到群里，日志和截图里有敏感信息也请先脱敏。', 'Quick privacy reminder: never post local bridge URLs with access tokens, proprietary firmware, or Flash dumps in the group or an issue, and redact any sensitive details from logs and screenshots.')}</p>
 <h2 id="downloads">${t('现在可下载的示例文件', 'Sample files available now')}</h2>
 <p class="point"><span>·</span><a download href="../lab/samples/f429-button-led-uart.elf">F429 · ${t('按键点灯固件', 'Button & LED firmware')} (.elf)</a> — ${t('首页交互示例对应的 STM32F429ZI 固件，适合用来体验本地加载 ELF。', 'The STM32F429ZI firmware from the home page demo, handy for testing local ELF loading.')}</p>
 <p class="point"><span>·</span><a download href="../kit/examples/automation/button.json">${t('自动化测试用例', 'Automation test case')} (.json)</a> — ${t('配合上方固件使用，演示自动按键输入和结果断言。', 'Pairs with the firmware above to show automated button input and assertions.')}</p>
 <p class="point"><span>·</span><a href="parts.html#files">${t('编码器器件示例', 'Rotary encoder part kit')}</a> — ${t('用 Part SDK 练习接线，对比正常、反接和断线时的串口输出。', 'Use the Part SDK to compare serial output with normal, swapped and disconnected encoder wires.')}</p>
 <p class="point"><span>·</span><a download href="../kit/examples/plugins/session-meter.mjs">Session Meter (.mjs)</a> — ${t('Tool SDK 最小插件示例，加载后可在工作台新增一个实时统计面板。', 'A minimal Tool SDK plugin that adds a live stats panel to the workbench.')}</p>
 <p>${t('桌面便携包（Windows x64、Linux x64 / ARM64、Apple 芯片 Mac）、离线 Web 包、VS Code 扩展（VSIX）及完整 SDK 压缩包还在整理中，暂未公开发布。', 'Desktop portable builds (Windows x64, Linux x64 / ARM64, Apple silicon), the offline Web bundle, VS Code extension (VSIX), and full SDK archives are still in progress and not publicly released yet.')} <a href="install.html">${t('先看看各形态怎么用', 'See how each package works')}</a></p>
 <h2 id="github">GitHub</h2>
 <p>${t('代码仓库目前为私有状态，下面的链接仅对已有权限的成员开放，未登录或无权限打开时 GitHub 会返回 404。公开试用反馈请直接加 QQ 群。', 'The repository is currently private, so the links below only work for invited collaborators (GitHub will show a 404 otherwise). For public preview feedback, please use the QQ group above.')}</p>
 <p><a href="${repo}">${t('代码仓库', 'Repository')}</a> · <a href="${repo}/releases">${t('版本发布', 'Releases')}</a> · <a href="${repo}/issues/new/choose">${t('提交 Issue', 'Open an issue')}</a></p></article>`,
  );
}

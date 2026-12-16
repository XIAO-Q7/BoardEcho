import { shell, text, product } from './pages.mjs';
const repo = 'https://github.com/XIAO-Q7/BoardEcho';
export function community(lang) {
  const t = text(lang);
  const title = t('下载与反馈', 'Downloads and feedback');
  const desc = t(
    '当前开放的是在线预览。你可以直接运行实验，也可以下载手册中的示例。',
    'The browser preview is live. Run an experiment or download the examples from the manual.',
  );
  return shell(
    lang,
    'community',
    title,
    desc,
    `<article class="community">
 <div class="eyebrow">BoardEcho · v${product} · ${t('预览', 'Preview')}</div>
 <h1>${title}</h1><p>${desc}</p>
 <div class="actions"><a class="primary" href="../lab/">${t('在线仿真', 'Launch workbench')}</a><a class="secondary" href="matrix.html">${t('板型与测试结果', 'Compatibility')}</a></div>
 <h2 id="feedback">${t('遇到问题？', 'Need a hand?')}</h2>
 <div class="group-id"><span>${t('QQ 交流群', 'QQ group')} <strong>1139768563</strong></span><button type="button" id="copy-qq" class="secondary" hidden>${t('复制群号', 'Copy number')}</button><span id="copy-status" role="status"></span></div>
 <p>${t('打开 QQ，选择「找群」，输入上面的号码。请说明板型、固件版本、浏览器、接线和最短重现步骤，分别写下期望和实际结果。串口或引脚波形往往比一整份工程更有用。', 'Search for the number in QQ Groups. Include the target, firmware version, browser, wiring and shortest steps. Describe what you expected and what happened. A short trace is often more useful than an entire project.')}</p>
 <p class="note">${t('不要在群内或 Issue 里贴本机连接网址、密钥、私有固件或 Flash 文件。日志和截图请先脱敏。', 'Remove sensitive details from logs and screenshots. Never share bridge URLs, keys, proprietary firmware or Flash files in the group or an issue.')}</p>
 <h2 id="downloads">${t('现在可以下载什么？', 'Available now')}</h2>
 <p><a download href="../lab/samples/f429-button-led-uart.elf">F429 · ${t('按键点灯', 'Button and LED')} (.elf)</a> · <a download href="../kit/examples/automation/button.json">${t('测试用例', 'Test case')} (.json)</a> · <a href="parts.html#files">${t('编码器示例', 'Encoder kit')}</a> · <a download href="../kit/examples/plugins/session-meter.mjs">Session Meter (.mjs)</a></p>
 <p>${t('Windows x64、Linux x64 / ARM64、Apple 芯片 Mac 的便携包，以及 Web、VSIX、完整 SDK 和示例包还未公开发行。', 'Portable applications for Windows x64, Linux x64 / ARM64 and Apple silicon, the Web archive, VSIX, full SDKs and example bundles have not been publicly released yet.')} <a href="install.html">${t('各版本怎么用', 'Installation guide')}</a></p>
 <h2 id="github">GitHub</h2>
 <p>${t('代码仓库目前为私有。下面的入口仅限已有权限的成员，未登录或没有权限时 GitHub 可能显示 404。公开反馈请先用 QQ 群。', 'The repository is private. These links require access and may show a 404 otherwise. For public feedback, please use the QQ group above.')}</p>
 <p><a href="${repo}">${t('代码仓库', 'Repository')}</a> · <a href="${repo}/releases">${t('版本下载', 'Releases')}</a> · <a href="${repo}/issues/new/choose">${t('提交 Issue', 'Open an issue')}</a></p></article>`,
  );
}

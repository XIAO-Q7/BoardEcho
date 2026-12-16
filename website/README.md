# BoardEcho website / 官网与手册

Run at the repository root with Node 24 and the product dependencies. For a fresh checkout, follow the root README first (`npm ci --include=dev`, `npm run bootstrap`). The site does not fetch missing engines or prebuilt examples. From a prepared tree:

- `npm run build:site` rebuilds the protocol and workbench, then generates `dist/site/`. Only this directory belongs on the static host. `dist/site/lab/` contains the original browser workbench. No changes to Web.zip, VSIX, portable bundles, CI or deployment.
- `npm run test:site` tests a project-path deployment in Chromium using the product's Playwright setup. `npm run test:browser` exercises the workbench separately.
- `npm run preview:site` serves just the output on `http://127.0.0.1:4177/` until Ctrl+C. Do not double-click the HTML. Use HTTPS outside localhost. Both `zh/` and `en/` can be linked directly. No domain is hardcoded.

在仓库根目录运行以上命令。已有工作台和 SDK 编译产物、只修改文案时，可用 `node website/build.mjs` 重新生成官网。生成目录为 `dist/site/`，不可在里面存放手工修改的文件。首次构建参见根 README。没有在发布或推送时自动上线的步骤。

## Content / 维护文案

`manual/*.txt` is UTF-8. Each chapter starts with `# slug 中文 || English`; a section uses `## anchor 中文 || English`. Use one paragraph per line. Put `- `, `1. ` or `! ` before the pair for a bullet, a numbered step or a warning. Backticks, bold and local links are supported. Share executable code using triple backtick fences. Keep anchors stable. Search terms come from the headings, paragraphs and code. Both languages are generated together.

按段配对中英文；代码块共用一份，正文使用工作台实际控件名。改动内核、样例或器件后，按根 README 重新生成产物，别混用版本。网页目录包含许可文件和用于教学的单独示例，正式对外分发前需确认范围及许可。

`firmware.js` is bundled as an isolated worker. It uses the same engine and F429 images as `lab/`. Each input advances the board by a bounded interval. Pin levels, LED and UART come from the engine; the illustration is not a pinout or a wall-clock timing reference.

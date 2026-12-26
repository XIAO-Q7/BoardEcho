# BoardEcho 版本和发行

**日常验证、版本提案和试打包在本机执行。远端仅在推送正式版标签时构建，最多创建草稿，不部署网站或修改可见性。**

## 日常开发

按根 README 在 Linux x64 准备工具链、Chromium 和官方 Node 24（含 LICENSE）。从仓库根目录手动执行，首次安装依赖需要网络：

- `npm run ci:local`：安装锁定依赖，调用与正式版共用的 `npm run verify`，重建固件、WASM 和原生引擎，运行单板、浏览器、自动化和站点测试。可以验证尚未提交的改动。
- `npm run ci:local -- --package`：要求干净检出，执行上述验证后打包 Web、Linux x64、VSIX、两套 SDK 和示例，解压试跑并核对校验和。每次写到新的 `dist/preview-<提交前缀>-<随机串>/`，以最后输出的目录为准。不会打标签、上传或推送。已有同一干净提交的完整验证产物时，也可单独执行 `npm run release:preview -- dist/check-2`，目标目录必须为空。
- 普通分支推送、PR、合并和预发布标签均不触发远端流水线，也不提供手动触发入口。提交者应在 PR 中说明本地验证结果；审阅他人提交时应使用隔离且不含凭据的环境。Linux x64 试包不能代替其他平台实测。

## 生成更新日志与版本提案

根 `package.json` 是产品版本。`version.txt`、Rust crates、npm 工作区、锁文件和更新日志须与之匹配；用 `node tests/product-version.mjs` 核对。协议、插件、实验文件和 SDK ABI 仍独立版本化。VSIX 不会自动发布到扩展市场。

使用规范提交，如 `feat(gpio): 增加 ...`、`fix(timer): 修复 ...`、`perf: 优化 ...`。建议 squash 时核对标题。采用锁定的 Release Please 库从完整本地 Git 历史生成版本和中英文提交内容，无需提供个人令牌。不读取私有研发历史；`test`、`ci`、`chore` 默认隐藏。首次日志只覆盖本仓提交，发布前请在 PR 补充面向用户的首版介绍和已知限制。升级到正式版本时，经维护者审核可使用 Release Please 的 `Release-As: 0.1.0` 提交尾注指定版本，核对下次提案策略。

1. 基于最新 `main` 新建分支，使用完整历史和标签。执行 `npm ci --prefix tools/version --ignore-scripts` 和 `npm run release:propose` 预览。若上一版本还未打标签或没有面向用户的更改，不会生成新提案。
2. 执行 `npm run release:propose -- --write` 写入版本和日志，检查变更。重建后运行 `node tools/measure-samples.mjs` 复测示例，审阅差异，不手改测试结果。
3. 通过本地检查后提交版本变更，在干净检出上试打包，再推送分支并开 PR。远端不再自动开版本 PR。

## 人工确认与草稿

1. 审核并合入版本 PR，核对 `version.txt`、`CHANGELOG.md` 首节、实际合入的代码和分发授权。只有准备正式发版时，才在 `main` 的**版本变更提交**上创建 `v主版本.次版本.修订号` 标签（例如 `v0.0.1`）。推送前先在该干净检出运行 `python3 tools/release.py label --tag v0.0.1`，替换为实际标签。不要移动或重用标签。
2. 新推送的三段数字标签触发 `BoardEcho release`。先核验版本、更新日志、标签指向和主分支历史，再验证并构建四平台，解压试跑，汇总校验。Actions 中间产物保留 1 天。全部成功才创建含更新说明、完整日志和 SHA256SUMS 的 GitHub Release **草稿**。同名发行或草稿不会覆盖；上传中断时先检查残留草稿。
3. 检查草稿内各包、试用步骤、兼容性、签名和第三方许可，最后由维护者手动点击 Publish。没有自动推送到网站或市场的路径。

## 下载内容

- Web 静态站点：解压后通过 HTTP 提供，不能直接双击 HTML；无需安装编译器。
- Linux x64 / ARM64、Windows x64、macOS ARM64：自带 Node、原生单板、Web、CLI 和 MCP，见 [便携版](portable.md)。无代码签名、公证或通用系统兼容承诺。只有在对应系统上通过编译和解压验证的包才应提供。
- VSIX、器件 SDK、工具插件类型与示例、固件与电路示例。SDK 开发与重新编译需要对应工具；部分器件的外部示例驱动按各自文档另取。
- 校验和用于传输完整性，不是签名；制品生成不代表对外再分发许可。完整演练需要可用的各架构 GitHub 托管运行器和额度。

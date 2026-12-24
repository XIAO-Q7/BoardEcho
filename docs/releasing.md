# BoardEcho 版本和发行

**日常提交只验证，试用包按需手动生成。任何自动任务都不会正式发布、部署网站或修改可见性。**

## 日常开发

- 面向 `main` 的 PR 和推送到 `main` 的提交都运行 `npm run verify`，不打包或上传试用包。版本提案由独立工作流处理。
- 在 Actions 手动运行 `BoardEcho verification`。使用默认设置时，下载含 Linux x64 的基础试用包 `packages-base-<提交号>`；勾选 `all_platforms` 时，下载全平台汇总包 `BoardEcho-all-<提交号>`。两种方式的最终试用包均保留 7 天。先解压外层，再在里面执行 `sha256sum -c SHA256SUMS`。即使手动选择标签，也只生成试用包，不创建发行草稿。
- 全平台演练和标签构建中的基础包、`verified-build-inputs` 及各平台单项归档均为中间产物，只保留 1 天。推送 `v*` 标签时，汇总包也只在 Actions 保留 1 天，用于向发行草稿转交文件。平台缺失、校验失败、未执行跨端验证都不能进入草稿阶段。
- Linux x64 本地复现：按主 README 准备工具，使用官方 Node 24 发行版（含 LICENSE），从干净检出依次运行 `npm ci --include=dev`、`npm run verify`、`npm run release:preview`。输出默认在 `dist/release/`，为防止混版要求目录为空。也可传 `npm run release:preview -- dist/check-2` 指定新目录。不要混用不同提交的资源。

## 生成更新日志与版本提案

根 `package.json` 是当前构建的产品版本。官网、工作台、Rust crates、npm 工作区、VSIX、SDK 压缩包和便携版统一使用此版本。预演文件名附带 preview 和提交前缀。`version.txt` 是独立的发版审批标记，首次提案合并前保留 `0.0.0`，不代表对外产品号。首个候选为 `0.1.0-beta.1`。生成版本提案时同步可审查的包元数据与锁文件；`node tests/product-version.mjs` 检查一致性。协议、外部插件、实验文件及 SDK ABI 仍独立版本化，不能随产品发版强制升级。VSIX 不会自动发布到扩展市场。

使用规范提交，如 `feat(gpio): 增加 ...`、`fix(timer): 修复 ...`、`perf: 优化 ...`。建议 squash 时核对标题。采用锁定的 Release Please 库从完整本地 Git 历史生成版本和中英文提交内容，无需提供个人令牌。不读取私有研发历史；`test`、`ci`、`chore` 默认隐藏。首次日志只覆盖本仓提交，发布前请在 PR 补充面向用户的首版介绍和已知限制。升级到正式版本时，经维护者审核可使用 Release Please 的 `Release-As: 0.1.0` 提交尾注指定版本，核对下次提案策略。

1. 主分支推送或手动执行 `BoardEcho version proposal`，下载 `version-proposal`。若上一版本已被合入但尚未打标签，或无面向用户的更改，则等待，不重复生成。
2. 在与提案相同的提交上建分支，审阅 `version.patch`，再用 `git apply --check` 和 `git apply` 应用，提交版本、包元数据与更新日志并开 PR。也可本地 `npm ci --prefix tools/version --ignore-scripts` 后运行 `npm run release:propose` 查看，追加 `-- --write` 写入文件。不要在浅克隆、缺失标签或已有未提交版本改动时执行。
3. 可选自动开 PR：仓库允许创建 PR 且 `BOARDECHO_AUTO_PR=true` 时，写入任务只接受列明的版本、日志、包元数据与锁文件。不要在 `automation/boardecho-version` 手工维护内容。首发说明写在主分支 `CHANGELOG.md` 的 first-release 标记之后，提案会将它插入首版条目。合并前验证提案，合并后以 main 验证为准。

## 人工确认与草稿

1. 审核并合入版本 PR，核对 `version.txt`、`CHANGELOG.md` 首节、已通过的验证及分发授权。确认后由维护者在**该版本变更提交**上创建并推送同名带 `v` 的 Git 标签（例如 `v0.1.0-beta.1`）。标签会在仓库可见，勿将其视为私下演练。不要移动或重用标签。
2. 标签必须属于 main 历史并对应当前检出；预发布使用 `alpha.N`、`beta.N` 或 `rc.N`。所有平台完成后，自动核验资产清单，附上本次更新说明、完整历史和 SHA256SUMS，只创建 GitHub Release **草稿**。发现同名发行或草稿时停止，绝不覆盖；上传中断时人工核对残留草稿后再处理。普通提交、版本 PR 合并和手动演练都不创建标签或发行。
3. 检查草稿内各包、试用步骤、兼容性、签名和第三方许可，最后由维护者手动点击 Publish。没有自动推送到网站或市场的路径。

## 下载内容

- Web 静态站点：解压后通过 HTTP 提供，不能直接双击 HTML；无需安装编译器。
- Linux x64 / ARM64、Windows x64、macOS ARM64：自带 Node、原生单板、Web、CLI 和 MCP，见 [便携版](portable.md)。无代码签名、公证或通用系统兼容承诺。只有在对应系统上通过编译和解压验证的包才应提供。
- VSIX、器件 SDK、工具插件类型与示例、固件与电路示例。SDK 开发与重新编译需要对应工具；部分器件的外部示例驱动按各自文档另取。
- 校验和用于传输完整性，不是签名；制品生成不代表对外再分发许可。完整演练需要可用的各架构 GitHub 托管运行器和额度。

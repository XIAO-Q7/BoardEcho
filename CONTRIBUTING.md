# 反馈与贡献 / Feedback and contributions

新增或修改外接器件，请附[器件验收记录](part-sdk/MODEL-CHECKLIST.md)。未上板可以提交仿真记录，请明确标注实物未测，分开填写虚拟延时与电脑运行成本。

For new or changed parts, include the [validation worksheet](part-sdk/MODEL-CHECKLIST.md). Simulation-only results are welcome when labelled as such. Report virtual latency and host cost separately.

发现问题或有功能建议？先查[已知限制](https://boardecho.pages.dev/zh/matrix)和[已有讨论](https://github.com/XIAO-Q7/BoardEcho/issues)。登录 GitHub 后即可[提交 Issue](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose)，也可以在 QQ 群 **1139768563** 交流。

报告问题时，请写明 BoardEcho 版本、系统、板型、启动方式、接线和最短复现步骤，以及你预期和实际看到的结果。若有实板对照，请把仿真记录和实板测量分开列出。能用内置示例复现时，贴出示例链接和操作顺序即可。

不要发送本机桥接网址、密钥、板卡标识、私有固件、Flash 或未审查的日志。怀疑安全问题时不要公开贴出敏感细节，先向维护者索取私下联系渠道。群聊不是保密渠道。

提交改动时，先 Fork 仓库，在自己的分支上修改，再向 `main` 发起 Pull Request。说明使用场景，行为变更请附最小测试和反例。不要按固件名称、地址或样例特判。在 Linux x64 上按 [README](README.md) 准备工具链和 Chromium，运行 `npm run ci:local`。在 PR 中注明环境、验证结果和没跑的测试。仅修改文档时，说明核对了哪些链接或操作步骤即可。

## 提交贡献

你保留自己的著作权，无需转让版权或另签 CLA。贡献沿用所修改内容的[许可](LICENSING.md)：原创代码（包括文档中的代码块）通常为 Apache-2.0，原创文章和教学示意图通常为 CC BY 4.0；已有单独许可的文件遵循原条款。混合提交分别适用。引用第三方材料时请列出来源、版本、许可和改动，保留所需声明。不要提交无权公开分发的代码、固件、ROM、工具链或素材。

向本项目提交代码或文档时，请先阅读 [DCO 1.1](https://developercertificate.org/)，确认有权提交，并在自己的每个新贡献提交中用 `git commit -s` 添加 `Signed-off-by: 姓名 <邮箱>`。这不是加密签名。请先检查 Git 配置：姓名、邮箱及签署记录会进入 Git 历史，可长期公开保存和再分发。不要代他人签署。只提问题或反馈不需要签署。

## Contributing changes

Check the [support matrix](https://boardecho.pages.dev/en/matrix) and [existing issues](https://github.com/XIAO-Q7/BoardEcho/issues) first. Sign in to GitHub to [report a bug or request a feature](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose), or join QQ group **1139768563**. For a bug, include the BoardEcho version, host OS, board, boot mode, wiring, shortest steps to reproduce, and expected versus actual results. If a built-in example reproduces it, link to it and list your inputs. Keep simulation results separate from hardware measurements.

Never post credentials, bridge URLs, board identifiers, private firmware, Flash dumps or unreviewed logs. Ask the maintainers for a private channel before sharing sensitive details.

Fork the repository, make changes on a branch and open a pull request against `main`. Explain the use case. For behaviour changes, include a minimal test and a control. Avoid firmware-specific shortcuts. On Linux x64, set up the toolchain and Chromium as described in the [README](README.en.md), then run `npm run ci:local`. Include your environment, results and any skipped tests in the PR. For documentation-only changes, list the links or steps you checked.

You retain your copyright. No copyright assignment or separate CLA is required. Contributions follow the [terms of the material](LICENSING.md): normally Apache-2.0 for original code (including snippets) and CC BY 4.0 for original prose and instructional diagrams. Respect file-specific terms and apply each licence separately in mixed changes. Document the source, version, licence and changes for third-party material and preserve required notices. Do not submit code, firmware, ROMs, tools or assets you cannot redistribute publicly.

Read the [DCO 1.1](https://developercertificate.org/) before submitting code or documentation. Certify your right to contribute by adding `Signed-off-by: Name <email>` to each new contribution commit of your own with `git commit -s`. This is not a cryptographic signature. Check your Git identity first: your name, email and sign-off enter Git history and may be kept publicly and redistributed indefinitely. Never sign for someone else. Issue reports and feedback do not require sign-off.

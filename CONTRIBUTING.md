# 反馈与贡献 / Feedback and contributions

新增或修改外接器件，请附[器件验收记录](part-sdk/MODEL-CHECKLIST.md)。未上板可以提交仿真记录，请明确标注实物未测，分开填写虚拟延时与电脑运行成本。

For new or changed parts, include the [validation worksheet](part-sdk/MODEL-CHECKLIST.md). Simulation-only results are welcome when labelled as such. Report virtual latency and host cost separately.

在 QQ 群 **1139768563** 或有权限访问仓库时的 [Issues](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose) 报告问题。先说明版本、系统、板型、启动方式、接线、操作顺序、预期与实际结果。如果报告差异，请区分仿真记录和实板测量，优先给可公开的最小复现。可先查[已知限制](https://boardecho.pages.dev/zh/matrix)。

不要发送本机桥接网址、密钥、板卡标识、私有固件、Flash 或未审查的日志。怀疑安全问题时不要公开贴出敏感细节，先向维护者索取私下联系渠道。群聊不是保密渠道。

建议改动先描述使用场景，附最小测试和反例。不要按固件名称、地址或样例特判。准备好依赖后执行 `npm run verify`，注明操作系统和没跑的测试。

## 提交贡献

你保留自己的著作权，无需转让版权或另签 CLA。贡献沿用所修改内容的[许可](LICENSING.md)：原创代码（包括文档中的代码块）通常为 Apache-2.0，原创文章和教学示意图通常为 CC BY 4.0；已有单独许可的文件遵循原条款。混合提交分别适用。引用第三方材料时请列出来源、版本、许可和改动，保留所需声明。不要提交无权公开分发的代码、固件、ROM、工具链或素材。

向本项目提交代码或文档时，请先阅读 [DCO 1.1](https://developercertificate.org/)，确认有权提交，并在自己的每个新贡献提交中用 `git commit -s` 添加 `Signed-off-by: 姓名 <邮箱>`。这不是加密签名。请先检查 Git 配置：姓名、邮箱及签署记录会进入 Git 历史，可长期公开保存和再分发。不要代他人签署。只提问题或反馈不需要签署。

## Contributing changes

Report the version, host, board, boot mode, wiring, input sequence and expected vs actual results via QQ **1139768563** or GitHub Issues if you have access. Distinguish simulation evidence from physical tests. Prefer a small shareable example. Never post credentials, bridge URLs, private images or unreviewed traces. Ask for a private channel for sensitive issues.

Discuss changes first. Include a failing case and a control, avoid firmware-specific shortcuts and record the result of `npm run verify`.

You retain your copyright. No copyright assignment or separate CLA is required. Contributions follow the [terms of the material](LICENSING.md): normally Apache-2.0 for original code (including snippets) and CC BY 4.0 for original prose and instructional diagrams. Respect file-specific terms and apply each licence separately in mixed changes. Document the source, version, licence and changes for third-party material and preserve required notices. Do not submit code, firmware, ROMs, tools or assets you cannot redistribute publicly.

Read the [DCO 1.1](https://developercertificate.org/) before submitting code or documentation. Certify your right to contribute by adding `Signed-off-by: Name <email>` to each new contribution commit of your own with `git commit -s`. This is not a cryptographic signature. Check your Git identity first: your name, email and sign-off enter Git history and may be kept publicly and redistributed indefinitely. Never sign for someone else. Issue reports and feedback do not require sign-off.

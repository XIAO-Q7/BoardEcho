# 反馈与贡献 / Feedback and contributions

新增或修改外接器件，请附[器件验收记录](part-sdk/MODEL-CHECKLIST.md)。未上板可以提交仿真记录，请明确标注实物未测，分开填写虚拟延时与电脑运行成本。

For new or changed parts, include the [validation worksheet](part-sdk/MODEL-CHECKLIST.md). Simulation-only results are welcome when labelled as such. Report virtual latency and host cost separately.

在 QQ 群 **1139768563** 或有权限访问仓库时的 [Issues](https://github.com/XIAO-Q7/BoardEcho/issues/new/choose) 报告问题。先说明版本、系统、板型、启动方式、接线、操作顺序、预期与实际结果。如果报告差异，请区分仿真记录和实板测量，优先给可公开的最小复现。可先查[已知限制](https://boardecho.pages.dev/zh/matrix)。

不要发送本机桥接网址、密钥、板卡标识、私有固件、Flash 或未审查的日志。怀疑安全问题时不要公开贴出敏感细节，先向维护者索取私下联系渠道。群聊不是保密渠道。

建议改动先描述使用场景，附最小测试和反例。不要按固件名称、地址或样例特判。准备好依赖后执行 `npm run verify`，注明操作系统和没跑的测试。贡献许可尚待确认，请先讨论；不要提交无权授权的源码、工具链或固件。

Report the version, host, board, boot mode, wiring, input sequence and expected vs actual results via QQ **1139768563** or GitHub Issues if you have access. Distinguish simulation evidence from physical tests. Prefer a small shareable example. Never post credentials, bridge URLs, private images or unreviewed traces. Ask for a private channel for sensitive issues.

Discuss changes first. Include a failing case and a control, avoid firmware-specific shortcuts and record the result of `npm run verify`. Contribution terms are pending. Don't submit files you cannot license.

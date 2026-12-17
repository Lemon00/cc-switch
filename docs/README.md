# 项目文档

本文档索引对应当前工作树（`package.json` 版本 1.0.5，版本信息核对日期 2026-12-17）。安装包发布状态以仓库 Release 为准，版本号不代表所有平台都已验收。

## 使用 CC Switch

- [中文用户手册](user-manual/zh/README.md)：安装、供应商、扩展、会话、路由、设置与故障排查。
- [聚合模式图文指南](guides/aggregation-mode-guide-zh.md)
- [Claude 官方账号管理](guides/claude-official-accounts-guide-zh.md)
- [Codex 官方登录保留](guides/codex-official-auth-preservation-guide-zh.md)
- [统一 Codex 会话历史](guides/codex-unified-session-history-guide-zh.md)
- [Codex Desktop 自定义模型可见性](guides/codex-desktop-custom-model-visibility-zh.md)
- 协议路由：[Claude 调用 Codex](guides/claude-codex-routing-guide-zh.md)、[Codex 调用 Claude](guides/codex-claude-routing-guide-zh.md)、[Codex 调用 DeepSeek](guides/codex-deepseek-routing-guide-zh.md)。
- 客户端接入：[Antigravity](agy-integration-zh.md)、[DeepSeek Harness](deepseek-harness-integration-zh.md)。
- 独立 CLI：[CLI 交互管理（TUI）](cli-tui.md)。
- [配置诊断、预览与恢复](guides/configuration-rescue-zh.md)：桌面与 CLI/TUI 救援流程。
- [聚合策略、请求决策与模型能力](guides/explainable-routing-zh.md)：优先级、会话绑定、能力证据与故障转移命令。

## 开发与维护

- [下一阶段发展规划](development-roadmap-2026-12.md)：对照 cc-switch 原版、Magpie 与 CLI 参考项目，说明发展方向、优先级、分阶段交付和验收标准。
- [下一阶段发展规划 v2（扩圈对标与 B+/C/D 阶段演进）](development-roadmap-2026-12-v2.md)：结合工作树现状、性能审查与外部生态工具，补充 B+ 收口及 C1/C2/D 阶段演进方案。
- [阶段 A 兼容性与交付记录](analysis/stage-a-2026-12.md)：五客户端矩阵、上游筛选、验证证据与平台限制。
- [阶段 B 实现与验证记录](analysis/stage-b-2026-12.md)：可解释路由、模型能力与 CLI/TUI 故障转移。
- [贡献指南](../CONTRIBUTING.md)：环境准备、开发、打包与提交。
- [当前架构](architecture.md)：前端、桌面适配、核心库、CLI 的职责及一致性边界。
- [四层依赖与重构清单](analysis/layer-boundaries-2026-12.md)：已核实的模块环、越层调用，以及逐项迁移和验收顺序。
- [测试指南](testing.md)：可复跑命令、测试隔离、模块 13 回归入口和验证范围。
- [模块划分](module-map.md)：16 个功能模块的编号、代码入口及审查边界。
- [Windows GNU 构建](windows-gnu-build.md)。
- [应用内更新摘要](../src/whats-new/README.md)、[发布清单脚本](../scripts/README.md)。

## 发布说明与项目政策

[1.0.5 发布说明](release-notes/v1.0.5-zh.md) · [1.0.4 发布说明](release-notes/v1.0.4-zh.md) · [1.0.3 发布说明](release-notes/v1.0.3-zh.md) · [1.0.2 发布说明](release-notes/v1.0.2-zh.md) · [1.0.0 发布说明](release-notes/v1.0.0-zh.md) · [CHANGELOG](../CHANGELOG.md)。仅维护独立版本记录，当前用法以用户手册为准。

[安全报告](../SECURITY.md) · [支持渠道](../SUPPORT.md) · [行为准则](../CODE_OF_CONDUCT.md)

## 文档维护约定

长期文档记录当前行为、职责和可复跑命令；临时审查清单、机器专属日志及已完成的迁移流水记录不作为长期文档维护。功能变化同时更新对应手册和测试入口，避免在多份报告中复制状态表。测试通过声明必须说明命令、平台和代码基线，历史记录不能代替当前工作树的验证。

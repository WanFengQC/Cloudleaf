# Round 43A：三平台真实验收前置修复

- 分支：`codex/integration-round21`（`main` 维持 `a564fd47b0f054ff360592af3ccb8d744021160f` 未改动，PR #1–#5 保持开放 Draft）
- 轮次基线：`a152f2a363bda6960d6322dbb45cf3e5ee0bca0f`（Round 42 最终交付）
- 冻结设计提交：`ddae7288d05a1d2a67110faa22d8aed0b35be37a`
- 实现提交：`dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3`（Core CI `48696768532`、Native CI `48696768460`）
- 最终归档交付提交：`9feb891d7b4d1987a1d903a4b77c0dca73267b70`（Core CI `48700829970`、Native CI `48700829879`，产出 `r43a.190` / `r43a.12` 三平台 `unsigned` 工件）
- 阶段状态：Round 43A 已完成；Round 43B 真实桌面验收为 `not-run/user-paused`（等待用户批准隔离环境与回滚授权）；**不执行真实系统安装、TSF 注册、输入法激活或默认输入法修改**，工件继续 `unsigned`，**CL-010 继续关闭**。

## 文档索引

- [前置修复设计契约](design.md)
- [前置修复总状态与十项问题答复](preflight-status.md)
- [Windows TSF 显示属性提供者与注册回滚](windows-tsf.md)
- [Linux / macOS 跨会话生产词库快照共享与多会话回执](shared-resource-snapshot.md)
- [Linux GNOME 46 剪贴板预览回退与 Fcitx5 模式持久化](gnome-clipboard.md)
- [macOS IMK 选区覆写、候选定位矩阵与 15 项选区替换验证](macos-imk.md)
- [运行时轮询、回执心跳与多宿主 I/O 审查](runtime-io.md)
- [顶层文档、依赖审计与三平台 CI 同步](docs-and-ci-sync.md)
- [Round 43B 真实桌面验收准备清单](acceptance-preparation.md)
- [证据索引](evidence/index.json)

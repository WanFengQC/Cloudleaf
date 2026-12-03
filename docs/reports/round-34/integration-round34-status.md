# Round 34 交付状态

实现 `939e62a66c404d03cd2da7c8b24d12123818cfe4`，来自 Round 33 精确基线 `111ac4f0a9dd06736ca28e3e60141e7b7ad4b457`。仅在 `codex/integration-round21` 开发。先行设计提交 `28971da3388b771fae2f298299d058e8973fe18c`。[设计](integration-round34-design.md)

| 验收项 | 状态 | 证据 |
| --- | --- | --- |
| A 实验候选真实入帧 | done | 实际输入和选择接口，共用现有提交事务 |
| B 固定数据及 Windows 回执 | done | 固定词典与 Witten–Bell 保首选模式的候选选择，三态、显式原文、旧修订和关闭回退 |
| C 共享搜索预算 | done | 普通先运行，同次修订剩余边、展开和驻留交由研究通道，触顶后保留普通结果 |
| D 排序研究 | done | 条件首选和同池 Trigram 对照，记录升降 |
| E 扩展开发覆盖 | done | 冻结 480，248 条真实候选池，232 条未运行及原因保留 |
| F 简拼结构方案 | done | 归档变种减少出边访问，逻辑展开与候选对照相同 |
| G 构建、回归和精确 CI | done（实现） | 16 项本地和实现提交 Windows/Linux push 已核验，交付 HEAD 验收见本地回执 |
| 默认输入性能 | partial | 简拼绝对延迟仍需达到 P95 ≤ 5 ms、P99 ≤ 10 ms |
| 长句救援质量 | partial | 全路径只允许一次交换或模糊，指定长句目标未展示 |
| 跨次整句上下文 | partial | 仅保留现有一字研究容量，透传键清除连续性 |
| 应用自绘原文 | blocked | 标准 TSF 候选行为接口没有独立原文动作，真实桌面暂停 |
| 正式语言及翻译质量 | blocked | 独立人工 gold、人员及授权、跨来源家族隔离未齐，Top-1、Top-5、MRR 均为 `null` |
| 真实桌面、TSF、长测 | not-run/user-paused | 无窗口宿主、模拟接口和 DLL 验证证据单列 |
| CL-010 | closed | 真实平台、语言质量、正式数据及产品性能门禁尚未满足 |

## 改动范围

- `cloudleaf-search` 的 `augmentation.rs` 管理共享剩余预算、实际边及多源融合。`context_pool.rs` 和 `character.rs` 补充宽度观测、严格剪枝和已见转移证据。`rescue.rs` 共用已有解释和图构建。
- `cloudleaf-input` 接入实验策略、候选身份、路径取证、当前修订及学习隔离。`round34_candidate_replay.rs` 复用实际输入与提交状态机。新增参考、事务和透传回归。
- Windows `input_review.rs`、`isolated_input.rs`、`isolated_translation.rs`、`session.rs` 处理显式启动、已批准模型验证、双引擎和固定数据无窗口测试。
- `scripts/audit_round34_language.py` 与 Python 测试完成固定开发候选和三元语言统计复现。数据来源及许可证保持各自既有范围。
- GitHub 工作流保留原矩阵，并为新轮次标记 Windows/Linux 工件。默认配置与已有系统注册入口保持原行为。

[候选事务](integration-round34-candidate-integration.md) · [语言质量](integration-round34-language-quality.md) · [数据和来源](integration-round34-data-resources.md) · [性能原始证据索引](integration-round34-performance.md) · [50 项产品状态](../cloudleaf-product-readiness.md)

## 完整本地回归

实际实现的 16 项检查全部退出 0，包含格式、Clippy 拒绝警告、locked/offline 构建、Rust 516 通过与 9 条有条件忽略、Rust 文档测试、Python 222 通过、工作区、依赖和许可证审计、算法基准、归档及资源核验。原始命令、源码 SHA、返回码、stdout 与 stderr 保存于 `.local/round21-runs/round34-checked-01` 至 `round34-checked-16`。16 个关键 Release 文件已在重放前独立冻结，完整身份在 `.local/round34-implementation-binaries/identity.json`。

同一资源的 480 条冻结语言回放与 Round 33 完整结果一致。68 条混排轨迹、933 个事件、1,676 行历史记录保持非时序一致。35 条纠错和 20 条正常旧用例共 761 行非时序一致。63 条 Marian 双向和 51 条完整性对照在本轮归档 Worker 上均与固定基线相同，已保留质量缺陷。定义查询、CLI、设置和资源切换、双宿主与桥接、候选拒绝和原文事务分别保存原始回执。

837 组历史搜索完整结果一致，机械候选比较 188,325 次。2,186 条旧参考与 1,548 条随机参考通过，5,120 个旧准入小图、3,528 组独立 Reference 随 Rust 全量回归复跑。两条实际图轨迹保留 349 个未触顶、52 个触顶和其中 43 个历史恢复图。171 键的 78 与 79 两个事件均为第 1，79 空格 Applied。

历史差分首轮因工作树 CRLF 与 Git 对象 LF 不同而中止，直接使用实现提交的源码字节后复跑退出 0。固定候选归档脚本首次使用了路径后的 SHA 字段，改用路径列后通过。保留初始和重试的独立原始数据，见 `.local/round34-validation-final.json`。隔离 Windows 宿主事务固定测试记录 `.local/round21-runs/round34-win-experimental-final/`，当前预算记录为总 1,052 边、57,358 展开、198 同时路径，固定资源估算 115,071,845 → 122,636,854 字节（额外字符模型及两台引擎诊断预留）。

实现提交的 Windows/Linux push CI 已通过，四份同一提交工件的索引均已核对。交付提交的独立精确 CI、ZIP SHA-256、CRC、目录和许可，以及临时目录的升级、损坏拒绝、回退和设置迁移，记录在本地交付回执。[实现提交 CI](https://github.com/WanFengQC/Cloudleaf/actions/runs/46591769928)

## 外部门禁

生产范围仍使用默认 lexical、正式词频 `unknown`。实际 Windows 应用需有隔离、回滚、批准及测试记录。候选和翻译结果的正式质量仍需要独立人工样本和审核。固定研究模型及研究资源仅限当前许可的本地用途。正式 Windows 注册、安装、激活、真实桌面动作、长测、发布和 CL-010 均按本轮边界留待后续。

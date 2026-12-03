# Cloudleaf Round 31

实现提交 `9d1e0ffc1cc5ca2f8065dcb1dd8c5a321be7006a`。开发基线为 Round 30 `2852be4e30ac70dcc4c9b0b8ab3c87dd8e7450d0`。本轮保留紧凑准入整数键、排名索引提前释放及实际操作计数。独立首字母索引、规范音节跳转、共享前驱 Arena 和跨键增量均留有研究记录。

| 方向 | 状态 | 实测及验收 |
| --- | --- | --- |
| 固定预算候选格、提交 | automated-verified | 52 个触顶样本仍产出完整候选，保留原 43 个恢复图。349 个未触顶图逐边、逐弧一致。两个冻结目标均排第一，事件 79 为 Applied。GraphEdges、部分候选、原文回退与 guaranteed=false 保留 |
| 紧凑准入 | implemented | 释放仅为容量竞争存在的排名索引，再发布最终边和弧。排序键、先后次序及相同词条身份有差分验证 |
| 简拼专用索引 | research-only | 规范音节跳转减少字母探查，但准备态增加常驻内存且两轨 P95 回归。默认接入已撤回 |
| 共享前驱路径 | research-only | 候选及资源预算等价，节点回收有实测。两轨 P95 均回归，生产保留原 Path |
| 跨键中间状态 | research-only | 两种编辑可验证解释弧复用。风险场景和预算边界回退完整解析。候选格与事务仍全量计算 |
| 简拼延迟 | partial | 171 键 P95 24.112 → 22.283 ms，243 键 P95 31.988 → 31.041 ms。查看独立配对、长尾、活内存及正式门槛 |
| Worker | partial | 171 键 1.255×，6/12 单轮达标。243 键 1.865×，5/12 单轮达标。原来波动原因未建立 |
| 语言评估 | blocked | 27 条新待评审材料覆盖 10 类，全量保留人工待审核。正式 Top-1、Top-5、MRR 为 null，未知词频没有补值 |
| 真实桌面、TSF、长测 | not-run | 桌面继续 user-paused。CL-010 关闭 |
| macOS/Linux 系统适配 | not-implemented | Rust 共享核心可构建，系统交互未实现 |

## 报告与原始证据

- [候选图及路径结构](integration-round31-search-architecture.md)
- [索引、生命周期和内存](integration-round31-index-and-memory.md)
- [输入配对、长尾及分配](integration-round31-performance.md)
- [两条轨迹的 Worker 稳定性](integration-round31-worker-stability.md)
- [语言材料与跨键差分](integration-round31-language-readiness.md)
- [实现、资源和原始记录索引](integration-round31-evidence/index.json)

本轮代码和报告只提交到 `codex/integration-round21`。最终精确 Windows/Linux push CI、四个工件及原始日志的校验、临时发行升级和回退、保护分支与 Draft PR 核对写入 `.local/round31-delivery-receipt.json`。

## 历史回归与发布核验

本地复验实现提交 `9d1e0ffc1cc5ca2f8065dcb1dd8c5a321be7006a`。锁定工具链为 Rust 1.90.0 和 Edition 2024。基线的三项 Windows 恢复失败和后来安静重跑保留在 `.local/round21-runs/round29-final-04` 与 `.local/round21-runs/round29-verified-04`。退出码分别为 101 和 0，原始文件哈希在 `.local/round31-baseline/identity.json`。

| 检查 | 实际结果 | 原始记录 |
| --- | --- | --- |
| 历史搜索 | 837/837 完整结果与 Round 30 一致，188,325 次机械候选对照 | `.local/round31-legacy-search` |
| 参考与随机 | 2,186 条旧参考候选和 1,548 条随机参考候选的既有断言通过 | `.local/round21-runs/round31-reference2186`、`round31-reference1548` |
| 冻结研发评估 | 480 条完整结果一致，正式 Top-1、Top-5、MRR 均为 `null` | `.local/round31-language-regression` |
| 自动混排 | 默认关闭。68 条轨迹，共 933 个事件与 1,676 行。除耗时外完全一致，研发集为 55/68 首选、66/68 Top-10 | `.local/round21-runs/round31-mixed-replay` |
| Marian 双向与风险 | 63/63 真实输出及 51/51 机制对照与 Round 30、25 一致 | `.local/round31-translation-real` |
| 实际 Bridge | Worker 退出后发起任务成功、取消通过、Unknown 保持隔离 | `.local/round31-bridge-actual` |
| 独立入口 | CLI、设置宿主与研究释义通过固定配置和修订隔离回放 | `.local/round31-entry-replays`、`.local/round21-runs/round31-definition-real` |
| 双宿主词典生命周期 | 固定真实 CC-CEDICT、Unihan、补充层及 lexical，在两个无窗口宿主验证切换、回退、损坏拒绝、旧状态隔离与用户资料保护 | `.local/round21-runs/round31-resources-exact`、`round31-host-exact` |
| 真实无窗口 Worker 与 DLL | IPC 和现有 Windows 宿主实测双方向，真实本轮 DLL 用独立假 manager 完成装载与资源退还 | `.local/round21-runs/round31-worker-ipc-real`、`round31-host-translation-real`、`round31-dll-loader-real` |
| 本地 16 项 | 全部返回 0。全目标 Rust 488 通过、0 失败、7 条件忽略；Python 217 通过 | `.local/round31-checked-results.json` |

固定资源的不确定频率保持 `unknown`。ResearchOnly 补充词典仍默认关闭。回放没有改变离线权重、生成配置与默认评分。设置/候选、独立面板、平台适配、用户词库、活动词典与学习继续依赖现有隔离契约。

Round 30 第一版 `2d90d71` 的全目标 Clippy 返回 101，原因为音节弧索引循环触发 `needless_range_loop`。首批原始记录保留在 `.local/round21-runs/round30-verified-03`，随后中止该版本的回归。修复改用顺序不变的切片迭代，该轮修正后及本轮最终代码均按全套命令复验。Round 31 首次索引试验的用户层夹具校验失败也保留原文，按原私有身份契约改正后重新执行。

## 精确 push CI 与归档

Windows/Linux job、四份工件及原始 CI 日志的可信记录，以包含本报告的最终提交为绑定目标。交付时使用 `.local/round31-ci/final/summary.json`、`.local/round31-ci/final-downloads/downloads.json` 和 `.local/round31-delivery-receipt.json` 核验：每份工件独立计算 SHA-256 和 ZIP CRC，依赖清单及许可文件对照同一提交，逐文件验证来源锁，并实际在临时目录走升级、损坏拒绝和回退。该回执为生成于 push 完成后的记录。

真实应用与桌面保持 `not-run/user-paused`。TSF、长测与系统安装未执行。macOS 和 Linux 的系统输入法适配仍 `not-implemented`。CL-010 处于关闭状态。

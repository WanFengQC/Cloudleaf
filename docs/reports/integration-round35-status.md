# Round 35 交付状态

实现 `77d67c9ee5fbacb24b7d010fd3b66f9f058e929f`，Round 34 基线 `1afeefbb46bb075971064b4ed0e5f5b811319d67`。[设计](../integration-round35-design.md)

| 项目 | 状态 | 证据 |
| --- | --- | --- |
| A 独立阶段诊断 | done | 解释、词格、可达、评分、比较、物化、查重、救援、融合、候选 ID、发布与双宿主回执 |
| B 快速与按需深度 | done | 实际无窗口隔离入口。F9 请求及显式发布，F10 取消 |
| C 共享预算与候选事务 | done | 单全局计算槽、修订和资源身份绑定、实际停止与三态写入 |
| D 字符评分降本 | done | 实际模型查找近半，确定同分数、路径和预算。深度耗时仍单列 |
| E 召回与轻量排序 | partial | 冻结 480 条。57 条池内缺席 42 条有确定阶段证据，15 条未定因。原 57 条的实际可选召回没有增加 |
| 默认简拼 | partial | 成组准入在独立归档，默认 lexical 的简拼绝对门槛仍未通过 |
| 固定 Worker 并发 | partial | 普通和快速逐轮通过次数分别为 2／4、2／4，快速聚合倍率超限 |
| 工程回归与交付 | done | 16 项本地检查和全部既有专项回放。工件、精确 CI、迁移与回滚见最终交付回执 |
| 正式语言、翻译质量及模型分发 | blocked | 独立 gold 与真实语义审读待完成，正式语言指标 `null`，现代词频 `unknown` |
| 应用自绘原文与系统验收 | blocked | 真实桌面 `not-run/user-paused`。系统 TSF 操作与 8h／24h 未执行 |
| CL-010 | closed | 输入门槛、正式语言质量及真实环境准入待完成 |

[实际宿主](integration-round35-realtime-input.md) · [语言质量](integration-round35-language-quality.md) · [逐级失召回](integration-round35-recall-diagnosis.md) · [性能](integration-round35-performance.md) · [50 项产品验收](cloudleaf-product-readiness.md) · [原始证据索引](integration-round35-evidence/index.json)

本地 Rust 522 项通过、10 条条件忽略，Python 225 项通过。16 项源码检查逐条返回 0。837 组历史搜索、188,325 次机械对照、2,186 条旧参考、1,548 条随机参考、5,120 条图准入和 3,528 组独立 Reference 证据继续保留。480 条历史语言、68 条混排（933 事件、1,676 行）、35 条旧救援及 20 条正常控制（761 行）复跑。63 条双向 Marian 原译及 51 条完整性对照由本次归档 Worker 回放。历史纠错三条保持可选。各测试、源码、工具、资源和归档二进制的 SHA 与原始回执在索引中。

真实 Windows 应用、macOS、Linux 系统适配以及正式签名仍保留原产品范围。交付在临时目录按 unsigned 验证。

# Round 36 交付状态

实现 `86430b7c8cfaed197c8206ed9cf1047831ac8da7`，本地测试绑定同一提交。交付 SHA 和最终 CI 在外部回执登记。基线 `76fc9027081198370a83993bf7ea160c9aad96d2`。[设计](integration-round36-design.md)

| 方向 | 状态 | 依据 |
| --- | --- | --- |
| A 默认搜索 | partial | 确定的路径缓冲优化已实现，保留研究开关。默认性能门槛及尾部未放行 |
| B 跨键增量 | partial | 实际输入帧及解释图有差分证据，研究开关默认关闭 |
| C 失召回 | partial | 原 57 条在自适应策略新增 1，退出 0。前十和分页见专项报告 |
| D 长句及历史纠错 | partial | 单次交换、旧救援和真实提交均随固定样本验收。逐例展示见召回报告 |
| E 语言质量 | blocked | 真实冻结开发对照已跑。正式独立数据、审核及保管待补 |
| F 读音资源 | done / blocked | 独立带来源读音研究产物双构建一致。正式频率、人工消歧及发布仍受阻 |
| G Worker | partial | 完整并发门槛逐轮通过 3／30，汇总保留原始证据 |
| H 候选事务 | done | 真实无窗口宿主的 F9／F10、取消、旧修订、Applied、NotApplied、Unknown 及学习隔离。两处取消实测停止最大 0.169 ms |
| I 离线翻译 | partial | 明确标签顺序的有限完整性保护。原始译文保持，质量和发行许可仍待验 |
| J 平台准入 | not-run | 真实桌面 not-run/user-paused。TSF 系统操作、8h／24h 未执行，CL-010 关闭 |

Rust 529 项通过、10 项按既有条件忽略，Python 230 项通过。标准 16 项均返回 0。
旧 837 组、188,325 次机械对照、2,186 和 1,548 两套参考、5,120 词格小样、3,528 Reference、480 条历史语言、68 条混排、35 条救援、20 条正常控制，以及 63／51 翻译已保留原证据。具体执行与失败均在索引，阶段返回码如下。

本地专项 `standard`=0，`archive`=0，`search`=0，`product`=0，`translation`=0，`rescue`=0，`resources`=0，`native`=0。资格工具 `candidate-misses`=0，`candidate-expanded`=0，`candidate-paired`=0，`worker-link`=0，`worker-gates`=0。

[性能](integration-round36-performance.md) · [失召回](integration-round36-recall.md) · [开发语言质量](integration-round36-language-quality.md) · [读音资源](integration-round36-data-resources.md) · [翻译](integration-round36-translation.md) · [50 项产品需求](../cloudleaf-product-readiness.md) · [原始证据](integration-round36-evidence/index.json)

## 实际文件

路径缓冲测试、键间缓存、辅助融合与翻译使用可独立运行的现有入口。完整文件清单如下。

- `.github/workflows/ci.yml`
- `crates/cloudleaf-input/examples/round34_candidate_replay.rs`
- `crates/cloudleaf-input/src/lib.rs`
- `crates/cloudleaf-input/src/realtime.rs`
- `crates/cloudleaf-input/src/sentence.rs`
- `crates/cloudleaf-input/tests/incremental_cache.rs`
- `crates/cloudleaf-input/tests/language_integration.rs`
- `crates/cloudleaf-pinyin/src/lib.rs`
- `crates/cloudleaf-pinyin/src/prefix_cache.rs`
- `crates/cloudleaf-search/Cargo.toml`
- `crates/cloudleaf-search/src/augmentation.rs`
- `crates/cloudleaf-search/src/context_pool.rs`
- `crates/cloudleaf-search/src/profiling.rs`
- `crates/cloudleaf-search/src/schemes.rs`
- `crates/cloudleaf-search/src/search.rs`
- `crates/cloudleaf-translation-integrity/src/lib.rs`
- `crates/cloudleaf-translation-integrity/src/structure.rs`
- `crates/cloudleaf-translation-integrity/tests/structure.rs`
- `docs/integration-round36-design.md`
- `scripts/build_round36_reading_evidence.py`
- `scripts/round36_reading_evidence.py`
- `tests/test_round36_reading_evidence.py`

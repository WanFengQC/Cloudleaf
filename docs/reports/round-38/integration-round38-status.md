# Cloudleaf Round 38 交付状态

基线 `d302d37398534f1ed5dd1ae1df256f4682b98351`。设计 `ff719767119f37b6f565c1f7ad4908ca4db98286`。实现 `4e5622d4247c083adde8a8adae7c0262bbb485b8`。报告提交与最终 Windows/Linux push CI 身份由 `.local/round38-delivery-receipt.json` 绑定。唯一交付分支为 `codex/integration-round21`。

| 方向 | 状态 | 本轮范围 |
| --- | --- | --- |
| 紧凑搜索和准入 | partial | 实装有界固定边序列、同文槽索引、PositionDag 选择性批量与词格初始准入优化，保留各臂和正式门槛。 [搜索](integration-round38-search.md) · [性能](integration-round38-performance.md) |
| 词级语言模型 | done（研究） | 同一来源词级模型双构建，Rust 实际候选消费版本化统计、词元及字符证据、已确认的局部上下文。 [词级模型](integration-round38-language-model.md) |
| 条件首选及选择性精确 | partial | InputEngine 实际分页、候选身份与提交；保留首选退化和预算拒绝。 [候选质量](integration-round38-language-quality.md) · [固定召回](integration-round38-recall.md) |
| 正式数据及独立语言质量 | blocked | 正式频率 unknown。正式 Top-1／Top-5／MRR 为 null。229 项读音待真实审核，新独立来源待底层正文权利与语料范围核验。 [数据](integration-round38-data-resources.md) · [人工材料](integration-round38-manual-review.md) |
| Marian 解码与翻译质量 | partial | 可穷举反例、保守 Beam、受限再解码与反例保全。离线正式语义验收及替代权重仍有独立门禁。 [翻译](integration-round38-translation.md) |
| Worker 协作调度 | partial | 实装有界生成步让出及无正文活动提示，按真实模型、输入和独立 Worker 核验。 [Worker](integration-round38-worker.md) |
| 架构和需求追踪 | done（工程） | 统一词级研究入口、选择性精确与有界解码。50 项 ID 和顺序保留。macOS／Linux 系统适配尚未实现。 [架构](integration-round38-architecture.md) · [能力追踪](../cloudleaf-product-readiness.md) |
| 实际平台和全链路 | not-run | 真实桌面为 user-paused，TSF 操作和 8h／24h 长测继续未执行，CL-010 关闭。 |

默认 lexical、Greedy 和自动 Worker 档继续使用。新增路径为研究选择。所有非默认行为、观察到的质量退化和计数限制由各专项报告详列。真实应用、正式语料和独立人工评估各有数据及授权门槛。

## 修改范围

- `cloudleaf-search` 搜索、词格、字符候选池、直接索引、紧凑路径、候选融合、词级评分、诊断和相应测试。
- `cloudleaf-input` 深度计算、显式研究快照、会话确认上下文、候选 ID、实际分页与回放断言。
- `cloudleaf-offline` 保守 Beam 终止、独立 EOS 候选、实际步数和有界二次解码，保留旧 Beam 对照。
- `cloudleaf-translation-ipc`、独立 Worker 和 Windows 隔离适配中的活动消息、协作让出、真实取消和指标。
- 固定统计驱动、CI 工件命名、证据索引与本轮报告。源码、模型、语料、二进制、命令和历史失败各自记录哈希。 [完整索引](integration-round38-evidence/index.json)

## 工程验证

基线交付 `d302d37398534f1ed5dd1ae1df256f4682b98351`。Round 37 复核包含 1,514 条原始证据与二进制
记录、28 个源码、9 个资源锁和 5 个 ZIP。文件差异 0。实施提交为 `4e5622d4247c083adde8a8adae7c0262bbb485b8`。

| 检查 | 命令 | 退出码 | 耗时（秒） |
| --- | --- | ---: | ---: |
| round38-checked-01 | `C:\Program Files\Git\cmd\git.EXE diff --check` | 0 | 0.20 |
| round38-checked-02 | `C:\Users\EDY\.cargo\bin\cargo.EXE fmt --all --check` | 0 | 2.39 |
| round38-checked-03 | `C:\Users\EDY\.cargo\bin\cargo.EXE clippy --workspace --all-targets --locked --offline -- -D warnings` | 0 | 36.22 |
| round38-checked-04 | `C:\Users\EDY\.cargo\bin\cargo.EXE test --workspace --all-targets --locked --offline` | 0 | 198.31 |
| round38-checked-05 | `C:\Users\EDY\.cargo\bin\cargo.EXE test --workspace --doc --locked --offline` | 0 | 9.80 |
| round38-checked-06 | `C:\Users\EDY\.cargo\bin\cargo.EXE build --workspace --release --locked --offline` | 0 | 269.33 |
| round38-checked-07 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/check_workspace.py` | 0 | 2.64 |
| round38-checked-08-resume1 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE -m unittest discover -s tests -p test_*.py -v` | 0 | 126.94 |
| round38-checked-09 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/audit_windows_dependencies.py --audit-binary C:/Users/EDY/WebstormProjects/Cloudleaf/.local/audit-tool/bin/cargo-audit.exe --output .local/round38-checked-windows-audit.json` | 0 | 18.77 |
| round38-checked-10 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/benchmark.py --iterations 100 --output .local/round38-checked-input-performance.json` | 0 | 29.56 |
| round38-checked-11 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/evaluate_algorithms.py --output-dir .local/round38-checked-algorithm-v1` | 0 | 7.08 |
| round38-checked-12 | `C:\Users\EDY\.cargo\bin\cargo.EXE build -p cloudleaf-input --examples --release --locked --offline` | 0 | 61.03 |
| round38-checked-13 | `C:\Users\EDY\.cargo\bin\cargo.EXE build -p cloudleaf-search --examples --release --locked --offline` | 0 | 11.83 |
| round38-checked-14 | `C:\Users\EDY\.cargo\bin\cargo.EXE build -p cloudleaf-offline --examples --release --locked --offline` | 0 | 88.59 |
| round38-checked-15 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/check_offline_vendor.py .` | 0 | 0.45 |
| round38-checked-16 | `C:\Users\EDY\AppData\Local\Programs\Python\Python312\python.EXE scripts/audit_translation_dependencies.py --audit-binary C:/Users/EDY/WebstormProjects/Cloudleaf/.local/audit-tool/bin/cargo-audit.exe --output .local/round38-checked-translation-audit.json` | 0 | 11.59 |

实际标准输出、错误输出、返回码和各文件哈希位于 `.local/round21-runs/` 中各检查标签同名目录。中断的旧输出也单独保留。
Rust 单元／集成汇总为 547 通过、0 失败、10 忽略。
Python 实际执行 232 项，整体退出码 0。

## 固定历史回归

| 固定项目 | 本轮结果或证据 |
| --- | --- |
| 837 历史搜索及 188,325 机械差分 | 837 组中 837 组与 R37 完整结果相同，原始机械对照保留 188,325 次。原始路径 `.local/round38-legacy-search-final` |
| 2,186 条专项参考 | 退出码 0。原始路径 `.local/round21-runs/round38-reference2186` |
| 1,548 条随机参考 | 退出码 0。原始路径 `.local/round21-runs/round38-reference1548` |
| 5,120 图准入、3,528 独立 Reference | Rust 工作区检查退出码 0，逐测试结果见 stdout。原始路径 `.local/round21-runs/round38-checked-04` |
| 历史实图 | 349 未触顶、52 触顶，43 历史恢复。完整投影相同 True。原始 `.local/round38-graph-regression` |
| 371 个增量图、其中 46 个触顶 | 371 个，46 个触顶。原始路径 `.local/round38-intersection-regression` |
| 228 条派生读音研究 | 复跑 228 条，1 条仍因输入长度隔离，保留 8 组真实路径回执。原始路径 `.local/round38-readings-runtime` |
| 480 条固定语言开发对照 | 480/480 完整结果一致，正式语言质量为 null。原始路径 `.local/round38-language-regression` |
| 产品回放证据复核 | 首次比较退出 1，因为估算内存增加 32 字节。修正验证后，同一词典、模型与夹具的 SHA-256 全部相同，四组各 120 条的候选、排列、分数和资源预算全相同。只复跑比较器，原始失败及其他六项回执保留。见 `.local/round38-product-recheck-phases.json` |
| 68 条混排、933 事件 | 退出码 0。原始路径 `.local/round21-runs/round38-mixed-compare` |
| 35 条救援及 20 条正常对照 | 退出码 0。原始路径 `.local/round21-runs/round38-rescue-driver` |
| 原生资源回退 | 退出码 0。原始路径 `.local/round21-runs/round38-host-exact` |
| 固定长句回退 | 退出码 0。原始路径 `.local/round21-runs/round38-win-literal-fixed` |
| 隔离宿主翻译 | 退出码 0。原始路径 `.local/round21-runs/round38-host-translation-real` |
| 独立 DLL 装载 | 退出码 0。原始路径 `.local/round21-runs/round38-dll-loader-real` |
| Marian 63 条双向、51 条完整性对照 | 63 条默认翻译、51 条对照，7 组真实模型执行，Greedy 原译变化 0。原始路径 `.local/round38-marian-matrix` |
| Worker 原 34 场景及协作实推 | 完成 46 项，错误 0 项，性能门槛见 Worker 报告。原始路径 `.local/round38-worker-matrix` |

## 工件与授权

证据索引绑定实现提交、资源锁与归档二进制。最终报告提交仅改报告，Windows/Linux push CI、四份工件及原始日志、工件 SHA-256／ZIP CRC／清单、许可及临时目录发布回执，统一由 `.local/round38-delivery-receipt.json` 绑定最终 HEAD。

真实 Windows 应用操作、TSF 注册激活及 8h／24h 长测为 not-run。正式语料授权、独立语言 gold、真实语义审核、模型分发许可和离线翻译人工验收保留各自准入。正式语言指标维持 null，CL-010 关闭。

## 正式产品退出条件

- 流畅性继续以端到端按键空闲 P95≤5 ms、P99≤10 ms 和真实推理并发 P95≤8 ms、倍率≤1.5 为门槛。共享搜索驻留与逻辑展开预算继续检查。
- 正式语言效果需要合格独立人工 gold、预登记、合法正文、全局来源隔离、heldout 封存及冻结的质量目标。试验得分保留开发分母。
- 正式语义和词频资源需要来源、许可证、署名、分发链以及实际审核。无观测量保持 unknown。
- 翻译需要独立的双向语义质量及断网产品验收。替代权重的固定下载许可与商业发行许可分别登记。
- 真实 Windows 应用、TSF 与长测继续待对应授权和证据。主分支和五个开放 Draft PR 由最终远程回执验明。CL-010 关闭。

## 依赖撤回复核

首次交付 `52a3c8b6b169b17b31d521e5d007d999158abf0d` 的 Windows 和 Linux push CI 均在精确依赖审计阶段失败。用最新 RustSec 数据库本机复现时，无已知漏洞项，命中 `pin-project-lite 0.2.17` 的撤回警告。两个原始作业日志和本机再现报告均已保留。 [首次 CI](https://github.com/WanFengQC/Cloudleaf/actions/runs/47022082002)

Crates.io 登记显示 0.2.17 与 0.2.18 均已撤回，0.2.19 可用。修订只更新 Cargo.lock、翻译依赖清单和对应许可文件路径。新版 Apache-2.0 与 MIT 原件的 SHA-256 和字节长度与旧版相同。没有改动 Rust 源码。新锁 SHA-256 为 `60f75362090a25ed5a13a832b2599887ea5e0a40c9b5cc9df0ac5605f3006d3d`。 [上游发布](https://github.com/taiki-e/pin-project-lite/releases/tag/v0.2.19) · [固定版本登记](https://crates.io/api/v1/crates/pin-project-lite/0.2.19)

依赖修复提交 `1c3d3b3107311ea57a88fad4f068e2315a4813be` 的 16 项标准检查全部退出 0。原始输出、退出码和标准检查汇总分别在 `.local/round21-runs/round38-dependency-checked-*` 和 `.local/round38-dependency-checked-results.json`。

验证了 16 个独立 Release 产物。与原 Round 38 实现相比，11 个 SHA-256 相同，5 个不同。新产物及二进制差分见 `.local/round38-dependency-binaries/identity.json` 和 `.local/round38-dependency-binaries/comparison.json`。

相同产物 `cloudleaf-ime.exe`、`cloudleaf_windows_ime.dll`、`examples/context_pool.exe`、`examples/input_trace.exe`、`examples/language_audit.exe`、`examples/mixed_input_trace.exe`、`examples/recall_diagnose.exe`、`examples/recent_context.exe`、`examples/rescue_probe.exe`、`examples/research_rank.exe`、`examples/round34_candidate_replay.exe`。

不同产物 `cloudleaf-bridge-headless.exe`、`cloudleaf-cli.exe`、`cloudleaf-translation-panel.exe`、`cloudleaf-translation-worker.exe`、`examples/offline_translate.exe`。

实际双向 Greedy 复跑 63 个固定样本，文本、解码统计和停止状态全部相同。原始输出及命令见 `.local/round38-dependency-smoke/greedy`。

真实模型 Bridge 与 Worker 的 13 个命名场景行为相同，涵盖双向结果、取消、恢复、退出和失败。原始证据见 `.local/round38-dependency-bridge`。

六组无窗口 Windows 隔离宿主和实际 Worker 专项通过。核心提交、双向推理、取消和无注册 DLL 装载的命令、输出及状态见 `.local/round38-dependency-native-phases.json` 和对应单项回执。

历史紧凑搜索、Beam 多臂质量和 46 组 Worker 时延证据仍严格绑定原 Round 38 实现。此处仅记录受依赖更改影响的正式构建与复核，实际桌面、TSF 注册及长测没有启动。

最终修订的双平台 CI、四份工件和版本校验见交付回执。 [证据索引](integration-round38-evidence/index.json)

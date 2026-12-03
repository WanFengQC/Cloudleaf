# Cloudleaf Round 37 交付状态

- 工作线 codex/integration-round21，Round 36 归档基线 0c52cbe5cfed2f655736ec84a211102d1a0a117c，设计 b5ea1d6376eda8888700f7f504fe6b8cd41f3d1f，实际源码 ab5f0fa715ca8e085f5a96a7f93dde30a0ca0edc。
- 启动核验 Round 36 旧记录 1,241 份、21 个源码 blob、8 个锁和 5 份下载，均无 SHA-256 差异。保护引用、原五个 Draft 的当前状态由最终回执核验。
- 发布决策保持关闭。正式词频 unknown，正式 Top-1、Top-5、MRR 为 null，默认输入排序和 Greedy 保留。

| 方向 | 状态 | 本轮范围 |
| --- | --- | --- |
| 拼音词典交集和增量词格 | partial | 独立开关、真实词典和逐键回归。简拼尾延迟仍超过门槛。 [搜索](integration-round37-search.md) |
| PositionDag | partial | 同输入逻辑预算、取消语义与路径对照，物理批量排除为独立研究特性。 [性能](integration-round37-performance.md) |
| 候选排序和真实选词 | partial | 统一排序、有界字符精确前沿，走显式发布和实际提交回执。 [召回](integration-round37-recall.md) |
| 正式语言资源 | blocked | 读音双审任务与同源统计消融已交付。独立 Gold、真实意图、正式词频和语言发布材料缺失。 [数据](integration-round37-data-resources.md) · [语言口径](integration-round37-language-quality.md) |
| Worker 和离线翻译 | partial | Worker 核验实际线程配置，固定 Marian 真实中英对照及 Beam 取舍保留。 [Worker](integration-round37-worker.md) · [翻译](integration-round37-translation.md) |
| 桌面、系统 TSF、8h/24h、平台产品验收 | not-run | 桌面处于用户暂停，保持未安装、未注册、未激活。macOS 和 Linux 原生输入接口仍未实现。 [50 项产品追踪](../cloudleaf-product-readiness.md) |

证据按实现提交及其锁定构建身份记录。最终交付提交只更新报告和证据索引。最终 HEAD 的 Windows/Linux push CI、四个 SHA-256 工件、原始日志和临时目录操作回执统一保存在 .local/round37-delivery-receipt.json。仓库的 [证据索引](integration-round37-evidence/index.json) 记录原始证据及二进制身份。归档保留失败结果，并排除大语料、模型权重和私有输入正文。

## 本地实际命令和返回码

Rust 全目标 537 通过、0 失败、10 条既有条件忽略。Python 232 项。锁定版本为 Rust 1.90.0。
逐命令输出、错误和版本身份在 .local/round21-runs/round37-checked-01 至 16，最后一次退出不会覆盖前面命令的结果。

| 项 | 命令（入口） | 退出 | 秒 |
| --- | --- | ---: | ---: |
| round37-checked-01 | `git.EXE diff --check` | 0 | 0.16 |
| round37-checked-02 | `cargo.EXE fmt --all --check` | 0 | 2.23 |
| round37-checked-03 | `cargo.EXE clippy --workspace --all-targets --locked --offline -- -D warnings` | 0 | 9.80 |
| round37-checked-04 | `cargo.EXE test --workspace --all-targets --locked --offline` | 0 | 141.53 |
| round37-checked-05 | `cargo.EXE test --workspace --doc --locked --offline` | 0 | 7.64 |
| round37-checked-06 | `cargo.EXE build --workspace --release --locked --offline` | 0 | 146.39 |
| round37-checked-07 | `python.EXE scripts/check_workspace.py` | 0 | 2.98 |
| round37-checked-08 | `python.EXE -m unittest discover -s tests -p test_*.py -v` | 0 | 84.83 |
| round37-checked-09 | `python.EXE scripts/audit_windows_dependencies.py --audit-binary C:/Users/EDY/WebstormProjects/Cloudleaf/.local/audit-tool/bin/cargo-audit.exe --output .local/round37-checked-windows-audit.json` | 0 | 11.06 |
| round37-checked-10 | `python.EXE scripts/benchmark.py --iterations 100 --output .local/round37-checked-input-performance.json` | 0 | 21.38 |
| round37-checked-11 | `python.EXE scripts/evaluate_algorithms.py --output-dir .local/round37-checked-algorithm-v1` | 0 | 4.86 |
| round37-checked-12 | `cargo.EXE build -p cloudleaf-input --examples --release --locked --offline` | 0 | 63.33 |
| round37-checked-13 | `cargo.EXE build -p cloudleaf-search --examples --release --locked --offline` | 0 | 14.39 |
| round37-checked-14 | `cargo.EXE build -p cloudleaf-offline --examples --release --locked --offline` | 0 | 54.41 |
| round37-checked-15 | `python.EXE scripts/check_offline_vendor.py .` | 0 | 0.41 |
| round37-checked-16 | `python.EXE scripts/audit_translation_dependencies.py --audit-binary C:/Users/EDY/WebstormProjects/Cloudleaf/.local/audit-tool/bin/cargo-audit.exe --output .local/round37-checked-translation-audit.json` | 0 | 10.77 |

专项原始入口和退出码：

- standard = 0
- archive = 0
- search = 0
- product = 0
- rescue = 0
- resources = 0
- native = 0
- candidate = 0
- candidate-summary = 0
- worker = 0
- position = 0
- position-graph = 0
- readings-runtime = 0
- fusion-profile = 0
- translation = 0

保留 Round 37 初次构建错误、正式准入和读音审核返回码 2 等原始日志。返回码 2 对应确实缺失的正式材料，发布门禁依旧关闭。

## 源文件修改范围

- 修改 `.github/workflows/ci.yml`
- 修改 `apps/cloudleaf-translation-worker/src/main.rs`
- 修改 `apps/cloudleaf-translation-worker/src/provider.rs`
- 修改 `apps/cloudleaf-translation-worker/tests/ipc_process.rs`
- 修改 `crates/cloudleaf-input/examples/round34_candidate_replay.rs`
- 修改 `crates/cloudleaf-input/src/lib.rs`
- 修改 `crates/cloudleaf-input/src/realtime.rs`
- 修改 `crates/cloudleaf-input/src/sentence.rs`
- 修改 `crates/cloudleaf-input/tests/incremental_cache.rs`
- 修改 `crates/cloudleaf-input/tests/language_integration.rs`
- 修改 `crates/cloudleaf-offline/examples/offline_translate.rs`
- 新增 `crates/cloudleaf-offline/src/beam.rs`
- 修改 `crates/cloudleaf-offline/src/lib.rs`
- 修改 `crates/cloudleaf-offline/src/marian.rs`
- 修改 `crates/cloudleaf-search/Cargo.toml`
- 修改 `crates/cloudleaf-search/src/augmentation.rs`
- 修改 `crates/cloudleaf-search/src/context_pool.rs`
- 修改 `crates/cloudleaf-search/src/lib.rs`
- 修改 `crates/cloudleaf-search/src/profiling.rs`
- 修改 `crates/cloudleaf-search/src/schemes.rs`
- 新增 `crates/cloudleaf-search/src/schemes/intersection_cache.rs`
- 修改 `crates/cloudleaf-search/src/search.rs`
- 修改 `crates/cloudleaf-search/src/transition_cache.rs`
- 修改 `crates/cloudleaf-search/tests/transition_cache.rs`
- 新增 `docs/integration-round37-design.md`
- 新增 `scripts/manage_round37_readings.py`
- 新增 `scripts/round37_corpus_ablation.py`
- 新增 `tests/test_round37_reading_review.py`

默认搜索的 837 组旧对照和 188,325 次机械差分保留完整语义。2,186 和 1,548 条专项参考回放通过。历史 480 条、68 条混排、35 条救援与 20 条控制以及隔离平台资源及 Worker 回执已由专项入口重放。原测试继续保留。

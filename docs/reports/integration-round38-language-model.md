# Round 38 词级研究语言模型

## 固定来源与双构建

复用 Round 37 语料锁、确切分区、近重复排除和同一分词程序。统计源为已固定批准进行本地研究的 Tatoeba 中文 2026-10-31 快照。实际参与计数的 84,955 条训练片段与 Round 37 完全一致，训练词元 541,697，其中 102,400 为未知标记。20,028 个观测词面产生 152,515 种观测词对，共 626,652 次转移。另有三种边界或回退符号。开发片段 11,067 条，80,318 个含句尾的预测位置。开发分区用于原统计对照和既有排除，模型计数只使用训练分区。训练和该诊断开发共享全局来源家族。

同一命令在 build-a、build-b 新目录独立执行，耗时 8.375／9.579 秒，退出码均为 0。两个目录内模型、频率明细、诊断损失和构建报告均字节相同。两份统计明细的 SHA-256 也与 Round 37 归档完全一致。

| 产物 | SHA-256 |
| --- | --- |
| word-context.tsv（2,619,185 字节） | 628281ad20e2ff48387bba26c117956f936c3ad1c387bb2bb03b46bea7f6a452 |
| report.json | d194b8bf72703aa9199a7c612d9be9322fa1911ce2dd57add01270a410c6f13e |
| observed-frequency.jsonl | e22e9965f046040110f381690f3398cfe9540144120096f8e7a75685945bbd14 |
| ablation-loss.jsonl | 7d7ec685c8eeeeb3f013f9377ab9b675d9dc32f9c3e0af126eb29de869e872a3 |
| 有效训练片段顺序摘要 | 11af94c5a6f1f9272554f8bfe0fef0c063fe2812a608aa49d1419de8bc125a33 |
| 词典 TSV | 03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431 |
| 语料来源政策 | 8bf055056057c74a4b4872b0f813c638890a7a9aa309aab24116f8e7564fe83a |

原始命令和源码身份在 .local/round21-runs/round38-word-build-a、round38-word-build-b。双构建汇总在 .local/round38-word-model/reproducibility.json。固定源、语料、模型和逐项统计保留在 Git 外。

## 模型与运行时合同

新 TSV 为 cloudleaf-word-context-v2。按固定顺序包含词典 SHA、有效语料 SHA、来源政策 SHA、research_only 标记，以及按 UTF-8 字典序排序的 W／B 观测行。既有 WordContextModel 继续解析 v1，平滑参数仍为 8。v2 使用 Round 37 预先确定的参数 4。输入快照校验完整文件 SHA，解析器同时验证词典绑定、行序、计数守恒、边界、图可达和原有资源限额。新模型只由显式研究配置提前加载。模型缺失或来源绑定不符时由研究入口拒绝，默认 lexical 继续独立工作。

v2 Unigram 取 P(w)=(C(w)+1)/(N+|V|)，句尾算一个预测位置。Bigram 取 P(w|h)=(C(h,w)+4P(w))/(C(h)+4)。BOS 是历史符号，EOS 是被预测的符号。未观测词映射到明确的未知词，未观测词对使用平滑回退。使用确定性 Q10 整数 log₂，在各自模型内按词元或字符长度归一化。词级、字符级、用户偏好和词典 lexical 保留独立字段。候选路径同时报告已观测词、内部词对、边界词对、未知词／字符，以及已有提交前文的单独支持和差值。未知前文没有对应上下文字段。研究路径评分先核对图边跨度、数据身份、词条 ID 和候选原文，避免混用不同词格路径。

针对实际 Rust WordContextModel 的五项专项均通过，覆盖 v1 行为保留、v2 有效与损坏资源、索引和独立逐项计数评分对照、已知／未知前文，以及跨词格路径误用。第一次锁定检查遇到并行工作中的 Cargo.lock 更新，已在锁生成后重跑通过，原始失败见 .local/round21-runs/round38-word-context-tests。成功见同级 round38-word-context-tests-recheck。

Round 37 同源统计中的困惑度 232.183→151.875 逐字节复现，只说明词元预测。实际候选评价以已加载 Rust 模型走 InputEngine 的独立回放为准。 [候选质量](integration-round38-language-quality.md)

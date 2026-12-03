# Round 38 统一候选、词级消融与条件首选

实现 4e5622d4247c083adde8a8adae7c0262bbb485b8，实际 Windows Release 回放二进制 SHA-256 为 223723fe8984d6306fa53205bbf2427884724f363c6ce86c646de23b3637670c。固定 480 条中 248 条可运行，共 8,427 键。原 229 条无法派生完整读音、3 条偏好路径超过 64 键，均以零贡献保留在 480 条分母，另有 22 条冻结开发、历史救援合计 33 案 552 键。词级研究使用同一个双构建 v2 模型，模型 SHA-256 为 628281ad20e2ff48387bba26c117956f936c3ad1c387bb2bb03b46bea7f6a452。

| 策略 | Top-1／5／10 | Applied | MRR /480 | 翻页动作 | 深算 P95（ms） |
| --- | ---: | ---: | ---: | ---: | ---: |
| stable | 55／88／96 | 96 | 0.143519 | 无观测 | 无深算 |
| deep-unified | 56／158／174 | 181 | 0.218699 | 31 | 55.492 |
| deep-unified-frontier | 55／171／186 | 195 | 0.227186 | 35 | 51.126 |
| deep-selective | 56／158／174 | 181 | 0.218699 | 31 | 49.106 |
| word-unigram | 22／92／138 | 181 | 0.115475 | 144 | 43.589 |
| word-bigram | 48／119／161 | 181 | 0.171022 | 87 | 40.497 |
| word-character | 99／153／166 | 181 | 0.259500 | 43 | 47.342 |
| word-joint | 91／156／174 | 181 | 0.251348 | 33 | 51.046 |
| word-conditional | 63／159／174 | 181 | 0.219661 | 30 | 39.515 |
| word-selective | 63／159／174 | 181 | 0.220058 | 30 | 36.345 |

## 首选逐案变化

| 策略 | 正→正 | 错→正 | 正→错 | 错→错 | 首选不变 | 词级预算拒绝 | 新 Applied／退出 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| stable | 0 | 0 | 1 | 4 | 243 | 0 | 0／85 |
| deep-unified-frontier | 0 | 0 | 1 | 4 | 243 | 0 | 15／1 |
| deep-selective | 0 | 0 | 0 | 0 | 248 | 0 | 0／0 |
| word-unigram | 0 | 4 | 38 | 79 | 127 | 60 | 0／0 |
| word-bigram | 0 | 20 | 28 | 72 | 128 | 60 | 0／0 |
| word-character | 0 | 56 | 13 | 44 | 135 | 60 | 0／0 |
| word-joint | 0 | 51 | 16 | 49 | 132 | 60 | 0／0 |
| word-conditional | 0 | 19 | 12 | 46 | 171 | 60 | 0／0 |
| word-selective | 0 | 18 | 11 | 41 | 178 | 69 | 0／0 |

统一排序 56／158／174、Applied 181。条件首选 63／159／174、Applied 181。条件首选加选择性精确 63／159／174、Applied 181。条件首选仍有正确首选退化。70 条为开发期推进目标，正式 Top-1／Top-5／MRR 均为 null。处于深算预算拒绝或词级证据不充分时保留当时融合顺序。条件首选两种搭配分别在 77 和 70 个案例提出提升，其余 171 和 178 个案例保留该次融合首选。其中预算拒绝分别为 60 和 69，包含在未提出提升的案例中。未触发、证据不足或候选不可发布的边界保留在逐案日志。深算时延为该次回放的观察值，正式并发和空闲时延见专门配对。

## 已知开发和救援对照

| 策略 | 22 条开发 Top-1／5／10 | 22 条开发 Applied | 33 条 Applied |
| --- | ---: | ---: | ---: |
| stable | 8／11／12 | 12 | 13 |
| deep-unified | 8／15／16 | 17 | 23 |
| deep-unified-frontier | 8／15／16 | 17 | 23 |
| deep-selective | 8／15／16 | 17 | 23 |
| word-unigram | 3／8／12 | 17 | 23 |
| word-bigram | 5／12／16 | 17 | 23 |
| word-character | 10／15／15 | 17 | 23 |
| word-joint | 13／15／16 | 17 | 23 |
| word-conditional | 10／16／17 | 17 | 23 |
| word-selective | 10／16／17 | 17 | 23 |

`word-unigram`、`word-bigram`、`word-character` 和 `word-joint` 是同一策略入口的消融。Joint 结合词级与字符级的名次份额。条件首选分别比较两种量纲的阈值，并验证已观测词、未知量、词对或前文、解释成本、用户学习要求及纠错风险。研究首选只能使用实际帧中已有的合法候选。新帧经实际 InputEngine revision、候选 ID、PageDown 和 Applied 回执。额外事务回归验证拒绝旧会话与资源、NotApplied 和 Unknown 不记录研究上下文且不重放，以及研究候选不产生学习凭据。

逐案候选身份、合并来源、观察分数、前沿计数、弃权、耗时及预算在 .local/round38-candidates-expanded、.local/round38-candidates-misses 和 .local/round38-candidates-paired，索引记录命令及原始身份。 [词级模型](integration-round38-language-model.md) · [召回](integration-round38-recall.md)

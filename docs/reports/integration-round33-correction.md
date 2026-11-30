# Round 33 纠错与模糊音救援

## 设计与验收边界

独立研究入口先以原配置完整执行普通检索，再试独立的救援候选。普通结果、原文、确认动作及其队列保持原契约。研究入口单独返回普通结果和救援证据。只在普通候选、研究词图和救援筛选都未触顶时展示救援。研究预览先保留普通首选和前部顺序，尾部至多两项留给救援；如果两种救援都有效，轮流取得，按正文去重。预览未接入输入引擎或系统候选窗口。

纠错开启且允许相邻交换才可请求救援。默认解析的完整合法音节保护不变。独立入口允许额外查找恰好一次相邻交换的合法读音，沿用输入不超过 32 字节、一次编辑和最多 128 条纠错弧。已有合法读音、分隔边界、原始大小写和字节位置保持。漏键、多键、近键继续遵循既有契约。本轮研究没有扩大这三种操作的准入。

模糊救援沿用现有启用组和方向，仅纳入一处已配置变化，精确路径的既有优先级与预算不变。研究词图只允许完整音节，避免例如 in→ing 时同词条的末尾前缀掩盖已获配置允许的模糊来源。两种救援都限定为一个词条覆盖全部按键的候选，该词条可为单字、多字词或词典已有短语，不拼接多条边成为句子。独立词图和普通词图分别遵守 16,384 边、200,000 展开和 50,000 驻留的默认上限。救援排名复用一个原有评分器，以普通路径的原始预算上下文独立记账，不声称两轮合计相当于一次生产查询。

先用普通语音和改写样本作差分，再测真实固定词库下原文、候选、变化来源、预算、停用等价和额外耗时。例句只作研发诊断；正式纠错召回率、误改率和语言准确率依赖独立人工材料。

## 固定真实词典对照

共 35 个开发用例，每项按 AB/BA 重复八次，普通与救援使用同配置和数据。原始首选以及普通完整候选保持探针断言。不同行的救援尾部容量独立；耗时为本机研究观测。正式纠错指标保持空。

| 用例 | 分组 | 模式 | 普通名次 | 救援预览名次 | 补充数 | 普通 / 救援 P95 ms | 状态 |
| --- | --- | --- | ---: | ---: | ---: | --- | --- |
| old-17 | published | transpose | — | 9 | 2 | 0.420 / 0.599 | Complete |
| old-18 | published | transpose | 1 | 1 | 0 | 2.253 / 1.963 | Complete |
| old-19 | published | fuzzy | — | 10 | 2 | 0.762 / 0.851 | Complete |
| tr-01 | transpose | transpose | — | — | 2 | 2.678 / 1.809 | Complete |
| tr-02 | transpose | transpose | — | — | 2 | 1.863 / 3.906 | Complete |
| tr-03 | transpose | transpose | — | 9 | 2 | 1.317 / 2.102 | Complete |
| tr-04 | transpose | transpose | — | — | 2 | 0.908 / 1.662 | Complete |
| tr-05 | transpose | transpose | 1 | 1 | 2 | 3.589 / 4.075 | Complete |
| tr-06 | transpose | transpose | — | — | 2 | 1.238 / 2.457 | Complete |
| tr-07 | transpose | transpose | — | — | 0 | 1.448 / 0.577 | Complete |
| fz-01 | fuzzy | fuzzy | 2 | 2 | 2 | 2.101 / 1.423 | Complete |
| fz-02 | fuzzy | fuzzy | — | 9 | 2 | 0.626 / 0.621 | Complete |
| fz-03 | fuzzy | fuzzy | — | — | 1 | 1.590 / 1.383 | Complete |
| fz-04 | fuzzy | fuzzy | 1 | 1 | 0 | 0.377 / 0.423 | Complete |
| nz-01 | clean | transpose | 1 | 1 | 0 | 1.489 / 1.022 | Complete |
| nz-02 | clean | transpose | 4 | 4 | 1 | 4.004 / 3.606 | Complete |
| nz-03 | clean | transpose | 3 | 3 | 1 | 3.077 / 3.378 | Complete |
| nz-04 | clean | transpose | 1 | 1 | 0 | 3.131 / 3.371 | Complete |
| nz-05 | clean | transpose | 3 | 3 | 0 | 5.044 / 3.484 | Complete |
| nz-06 | clean | transpose | 4 | 4 | 0 | 6.416 / 4.091 | Complete |
| nz-07 | clean | transpose | 1 | 1 | 0 | 0.798 / 1.192 | Complete |
| nz-08 | clean | transpose | 9 | 9 | 0 | 0.790 / 0.906 | Complete |
| nz-09 | clean | transpose | 2 | 2 | 0 | 4.321 / 1.611 | Complete |
| nz-10 | clean | transpose | 1 | 1 | 0 | 0.430 / 0.509 | Complete |
| nz-11 | clean | transpose | 1 | 1 | 0 | 4.045 / 3.042 | Complete |
| nz-12 | clean | transpose | 1 | 1 | 0 | 0.393 / 0.390 | Complete |
| tr-08 | transpose | transpose | — | 9 | 2 | 0.308 / 1.465 | Complete |
| nz-14 | clean | combined | 1 | 1 | 0 | 3.372 / 2.795 | Complete |
| nz-15 | clean | combined | 10 | 10 | 0 | 3.999 / 4.194 | Complete |
| nz-16 | clean | combined | — | — | 0 | 17.224 / 9.217 | Complete |
| nz-17 | clean | combined | 1 | 1 | 0 | 3.560 / 4.498 | Complete |
| nz-18 | clean | combined | — | — | 0 | 8.848 / 8.242 | Complete |
| nz-19 | clean | combined | — | — | 0 | 2.407 / 4.216 | Complete |
| nz-20 | clean | combined | — | — | 0 | 3.852 / 6.046 | Complete |
| nz-21 | clean | combined | — | — | 0 | 3.515 / 5.657 | Complete |

完整普通候选等价与研究排名、出处、代价及额外弧统计保留于 `.local/round33-language-real/rescue/stdout.txt`。实际提交继续使用普通候选与显式字面回退。

`paio` 的“票”进入研究预览第 9，`lali` 的“哪里”进入第 10，正常 `xiangfa` 的“想法”仍第一。35 个开发用例普通首选均一致。20 条独立干净控制中，两条产生额外尾部项，既有目标名次保持。该研究仍会给干净输入带来额外选项，且多条转置、模糊和长句仍未召回，不能用简单的首选保护推断误改率。七组规则的开／关、逐方向和跨规则歧义由实际 parser 与搜索合同的机械测试另行检查。

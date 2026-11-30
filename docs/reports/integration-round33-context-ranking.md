# Round 33 上下文整句候选

## 设计与边界

新增只在显式研究入口调用的字符候选。过程在同一词格、同一字符模型上访问实际保留的合法读音边，先使用保留边的后缀可达性，然后保留各位置的有界候选。同位置、同正文、同累计编辑数时，后续字符历史与剩余编辑容量相同。解释代价、用户偏好、字符分与 ID／解释边按原先全序比较，保留严格优胜者，平局保留先到路径。所有词条的正文均非空，所以同正文的词条序列不会构成严格前缀，同尾拼接不会破坏 ID 平局顺序。不同正文竞争同一位置容量时仍可能失去整句最优候选。

保留字符源原始分、候选稀疏路径和字面回退。驻留仅记实际同时存活的候选路径及临时扩展，反向可达位置数组长度至多 65。队列、去重合并次数、词格死端、跨正文宽度剪枝、候选池和部分结果分别观察。达到展开或驻留上限时，研究结果保留已完成的合法候选并明确标记预算，全局精确保证始终独立。正文去重的最终代价与先到顺序继承既有实现。

融合入口先在原预算内执行现有 lexical 显示搜索，将余下展开预算和扣除仍然保留的 lexical 候选后可用的驻留额度交给字符池。可用 lexical 首选占第一位置，余下按来源名次交替尝试，同正文聚合两个来源的真实名次。不同模型的原始分只用于各自的排序。两池和显示分别有上限，候选身份引用各自完整路径。仅研究入口接收可选的一个已确认前文字符，从字符模型编码查找开始，否则使用原句首标记。它不读取宿主、剪贴板、日志或用户资料。

默认 lexical、既有严格字符 ExactDag、历史结合词语增益的 Context Beam 与正式质量门禁继续保留。Round 24–25 的词语重排退化和 Round 32 的补充层扩池退化构成本轮反例。显示 Top-10、K50 研究池和实际提交分别报告。新模式不写用户资料，不接入生产输入设置。

## 固定输入的实际对照

精确实现 Release 归档、固定词典和模型的校验值见 `.local/round33-implementation-binaries/identity.json` 与 `.local/round33-language-real/identity.json`。每套资源以冻结工作表中 20 条非混排、1 条独立勘误与 7 个混排中文区间重放。另跑本轮单独固定的 22 条研究素材，按办公、口语、同音、专名与混排区间分层。这些由项目工作中提出，未用于模型训练，允许开发查看；组内样本量小，不能视为独立人工准确率。基础和补充词典模型分别按 SHA 绑定，补充层仍仅研究。

| 数据及分组 | 目标数 | lexical 前 10 | 精确字符前 10 / 50 | 旧 Context 前 10 / 50 | 新字符前 10 / 50 | 融合前 10 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| base-historical/round31-frozen | 20 | 12 | 12 / 13 | 13 / 14 | 12 / 14 | 13 |
| base-historical/round31-errata | 1 | 1 | 0 / 1 | 0 / 1 | 0 / 1 | 1 |
| base-historical/round31-mixed-span | 7 | 6 | 5 / 5 | 5 / 6 | 5 / 5 | 6 |
| base-development/office | 6 | 3 | 2 / 3 | 2 / 3 | 2 / 3 | 3 |
| base-development/conversation | 6 | 3 | 6 / 6 | 6 / 6 | 6 / 6 | 6 |
| base-development/homophones | 4 | 3 | 4 / 4 | 4 / 4 | 4 / 4 | 4 |
| base-development/proper-names | 3 | 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 |
| base-development/mixed-span | 3 | 3 | 3 / 3 | 3 / 3 | 3 / 3 | 3 |
| supplement-historical/round31-frozen | 20 | 12 | 12 / 12 | 11 / 12 | 12 / 12 | 13 |
| supplement-historical/round31-errata | 1 | 1 | 0 / 1 | 0 / 0 | 0 / 1 | 1 |
| supplement-historical/round31-mixed-span | 7 | 6 | 4 / 5 | 4 / 5 | 4 / 5 | 6 |
| supplement-development/office | 6 | 3 | 0 / 2 | 1 / 1 | 0 / 2 | 2 |
| supplement-development/conversation | 6 | 3 | 6 / 6 | 6 / 6 | 6 / 6 | 5 |
| supplement-development/homophones | 4 | 3 | 2 / 4 | 3 / 4 | 2 / 4 | 4 |
| supplement-development/proper-names | 3 | 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 |
| supplement-development/mixed-span | 3 | 3 | 2 / 3 | 3 / 3 | 2 / 3 | 3 |

| 六个既有未显示目标（基础词典） | 词格 | lexical10 | 字符 Exact50 | 旧 Context50 | 新字符50 | 融合显示 | 新字符展开 / 驻留峰值 / 宽度淘汰 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| 门口有一把蓝伞 | Some(true) | — | 2 | 1 | 2 | 4 | 49,407 / 188 / 24,376，None |
| 明早记得带饭 | Some(true) | — | — | 29 | — | — | 46,997 / 176 / 18,105，None |
| 请先核对付款账户 | Some(true) | — | 11 | 10 | 11 | — | 69,873 / 205 / 31,936，None |
| 请于周五提交报价 | Some(true) | — | — | — | 41 | — | 98,961 / 295 / 65,541，None |
| 回打电话 | Some(true) | — | — | — | — | — | 153,178 / 236 / 98,583，None |
| 许澄 | Some(true) | — | — | — | — | — | 44,461 / 177 / 2,219，None |

| 混排中文区间 | 目标 | lexical10 | 新字符50 | 融合显示 |
| --- | --- | ---: | ---: | ---: |
| review-21-span | 白翎 | — | — | — |
| review-22a-span | 保存 | 1 | 1 | 1 |
| review-22b-span | 文件 | 1 | 1 | 1 |
| review-23-span | 填到 | 5 | 9 | 6 |
| review-24-span | 元 | 1 | 1 | 1 |
| review-25-span | 净重 | 3 | — | 5 |
| review-26-span | 查询 | 1 | 1 | 1 |

融合只通过名次合并，保留 lexical 首选；相较于 lexical10，取其显示名次差用于逐例回看。完整明显提升或损失均计入，不把 K50 存在视为显示或提交。下表为各组融合展示相对 lexical10 的进入与离开计数。

| 组 | 新进入显示 | 退出显示 | 字符预算停止 | 最大驻留 |
| --- | ---: | ---: | ---: | ---: |
| base-historical | 1 | 0 | 1 | 335 |
| base-development | 5 | 1 | 0 | 257 |
| supplement-historical | 1 | 0 | 1 | 335 |
| supplement-development | 3 | 1 | 0 | 257 |

各组进入／退出 ID、实际不同来源候选、解释边、计算量与预算保留于回放原文及 `.local/round33-language-real/metrics.json`。完整混排的提交及旧工作表确认仍用实际输入事务验证，混排中文区间比较单独执行。没有将新研究池接入候选提交。

## 连续输入的局部上下文

两个隔离真实核心实例各选择对应前文并注入当前目标 Applied，再把实际保留的一个末尾汉字传给只读研究模型。空上下文、无关前文分别执行。改变输入目标、外部光标不可确认、隐藏输入、显式原文、翻译、Unknown 和失焦不产生新上下文。此研究不使用持久学习；既有可信学习和用户资料重开回归继续独立执行。

| 组合 | 情形 | 实际状态 | 目标名次 | 首选 | 预算 |
| --- | --- | --- | ---: | --- | --- |
| seat | confirmed | Some('择') | Some(2) | Some("坐位") | None |
| seat | absent | None | Some(1) | Some("座位") | None |
| seat | other | Some('请') | Some(2) | Some("坐位") | None |
| role | confirmed | Some('份') | Some(2) | Some("座位") | None |
| role | absent | None | Some(2) | Some("座位") | None |
| role | other | Some('请') | Some(3) | Some("坐位") | None |

正式 Top-1、Top-5、MRR 保持 `null`。真实系统未接入本研究状态。

## 退化与混排试验

基础档的融合在单独开发组新增 5 条可见目标，同时丢失原本可见的 development-06。补充档新增 3 条，同一条退出显示。原冻结组仅有 review-01 进入融合显示，六个历史缺席目标其余结果仍须按各池与真实显示分别观察。连续输入中，前文“选择”留下“择”使“座位”从第 1 降至第 2，“身份”后“作为”仍排第 2。可信来源、同宿主隔离与排名收益是不同条件，保留此反例，不启用跨次研究模式。

独立固定词典回放中，`lanyuR7-USB04baogao` 原首选“滥竽R7-USB04报告”，在临时用户层加入与历史目标无关的“蓝羽”专名后，该目标排第 1，`R7-USB04` 与两侧中文区间边界保持。另一条连续混排保持“保存CSV文件R7-USB04报告”，带负指数数字和 URL 继续逐字节原样。两个词典版本下四条显式原文动作均返回原键且不携带选词证据。用户层只在进程内构造，未写用户档案或生产数据。原始记录见 `.local/round33-language-real/mixed-lexicon`。

## 完整工作表的原生产选择事务

以同一精确实现 Release 的派生探针，分别重新组合、依候选 ID 明确选词，然后送入实际输入引擎的确认路径。实际系统写入由无窗口回执代表，研究融合候选未进该通道。27 条原样、候选允许的多个答案逐一运行，勘误另列。各行的显式原文均逐字节复现原键，无学习凭据。

| 样例 | 原候选名次 | 未导航 Enter Applied | 明确选词或第五项 |
| --- | ---: | --- | --- |
| review-01 | — | 门口有益把懒散 | 当前帧缺席 |
| review-02 | — | 明早记得大反 | 当前帧缺席 |
| review-03 | — | 清闲核对付款账户 | 当前帧缺席 |
| review-03-alt-1 | — | 清闲核对付款账户 | 当前帧缺席 |
| review-04 | — | 情欲周五提交报价 | 当前帧缺席 |
| review-05 | 2 | 作为 | Applied 座位 |
| review-06 | 1 | 作为 | Applied 作为 |
| review-07 | 1 | 签名 | Applied 签名 |
| review-08 | 4 | 签名 | Applied 千名 |
| review-09 | 1 | 银行行长 | Applied 银行行长 |
| review-10 | 2 | 形成 | Applied 行程 |
| review-11 | 1 | 重新生成 | Applied 重新生成 |
| review-12 | — | 活动大会 | 当前帧缺席 |
| review-13 | 2 | 手机卡 | Applied 手机壳 |
| review-14 | 4 | 尚方剑 | Applied 上飞机 |
| review-15 | 1 | 平安 | Applied 平安 |
| review-16 | 1 | 春风 | Applied 春风 |
| review-17 | — | 派哦 | 当前帧缺席 |
| review-18 | 1 | 想法 | Applied 想法 |
| review-19 | — | 拉力 | 当前帧缺席 |
| review-20 | — | 需成 | 当前帧缺席 |
| review-21 | — | 白领Q7 | 当前帧缺席 |
| review-22 | 1 | 保存CSV文件 | Applied 保存CSV文件 |
| review-22-alt-1 | — | 保存CSV文件 | 当前帧缺席 |
| review-23 | 5 | 天道ETA | Applied 填到ETA |
| review-24 | 1 | 128.50元 | Applied 128.50元 |
| review-24-alt-1 | — | 128.50元 | 当前帧缺席 |
| review-25 | 3 | 警钟2.75kg | Applied 净重2.75kg |
| review-25-alt-1 | — | 警钟2.75kg | 当前帧缺席 |
| review-26 | 1 | 查询ZX-42 | Applied 查询ZX-42 |
| review-26-alt-1 | — | 查询ZX-42 | 当前帧缺席 |
| review-27 | 1 | https://Example.net:8443/Prep?Q=2#Part | Applied https://Example.net:8443/Prep?Q=2#Part |
| review-13-ke | 1 | 手机壳 | Applied 手机壳 |

原始候选、未消费动作、来源、配置及回执见 .local/round33-worksheet-actions；该路径只用固定公开研发文字。

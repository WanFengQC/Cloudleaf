# Round 38 语言资源与正式准入

## 本地研究数据

沿用固定 Tatoeba 训练许可范围，双构建出实际可供 Rust 加载的研究词级模型。原语料、词频明细和派生模型留在本机。词元频率用词面次数／541,697 个训练词元。DF 用含词面的唯一来源句 ID 数／69,685 个有效来源句 ID。Zipf 用 log10(token frequency × 10⁹)，只对已观测词量化。缺失仍为 unknown，未用词典注释或用户学习反填。正式现代频率和面向发行的词性、义项对应关系、定向释义继续 blocked。 [词级模型](integration-round38-language-model.md) · [固定来源锁](../../../config/language/round23-research-corpora.json) · [Tatoeba 来源条款](https://tatoeba.org/en/terms_of_use)

## 独立来源资格审查

核定新候选 UD Chinese-GSD r2.19，提交 666317e1b3030c18ecc19871367f6a98eb77b137。它是独立于 Tatoeba 的繁体中文维基体裁候选。同一 zhgsd 并行组的简体转换、重复发布和同源内容按共同来源处理。官方树库页面列出 4,997 句、123,289 个 token。体裁和字形可确认，原文首次发布时间、修订时间、地区分布及实际输入意图没有得到验证。它的标注意义可用于考察来源方案，不能据此推断普通话输入需求和正式语料代表性。 [固定上游 README](https://github.com/UniversalDependencies/UD_Chinese-GSD/blob/666317e1b3030c18ecc19871367f6a98eb77b137/README.md) · [官方树库统计](https://universaldependencies.org/treebanks/zh_gsd/index.html)

| 项 | 本轮结论 |
| --- | --- |
| 商业、学习及改编 | 树库标注声明 CC BY-SA 4.0。上游明确 2019 年移除 NC 的许可范围是 UD 标注，并声明 Google 无底层正文著作权。正文训练和商用资格需另核 |
| 原文分发和作者署名 | 上游列有标注贡献者。逐句对应维基页面、修订、正文作者／例外及署名链未核，原文分发不放行 |
| 派生数值及模型分发 | 需确认正文适用许可、统计／权重衍生条件、同方式共享的发布方式及声明，当前不放行 |
| 文字、边界和分母 | 拟用 CoNLL-U 整数 ID 的 FORM 作为词级统计口径，排除多词 token 的范围行和空节点。若改为表面 token，另建明确口径，避免双计。文档 ID 缺失时 DF 为 null。Zipf 复用核定的 token 分母 |
| 词性和释义 | UPOS 由人工标注体系转换，XPOS 原生人工。来源审计仍缺，词性字段未提供双语义项或实际翻译标注 |

本轮只获取固定 README 和 LICENSE 元数据，分别为 3,075 和 202 字节，未获取正文或训练任何新模型。README SHA-256 为 f9748d8a752833c4fba6ecac6a15e1c87520c5f7ec39db73f6d84d3834e254f4，LICENSE SHA-256 为 899b1804a12ebc090b96339614eede1b64b686721b650a71430b55b5235f7f79。另存 .local/round38-independent-source/receipt.json 及命令回执。 [固定树库许可](https://github.com/UniversalDependencies/UD_Chinese-GSD/blob/666317e1b3030c18ecc19871367f6a98eb77b137/LICENSE.txt) · [UD 数据许可政策](https://universaldependencies.org/contributing/licensing.html) · [CC BY-SA 4.0 原文](https://creativecommons.org/licenses/by-sa/4.0/legalcode.en) · [CoNLL-U 格式](https://universaldependencies.org/format.html)

## 正式评估与人工材料

沿用 Round 37 的原 229 条复核和仲裁包，当前均 pending。已有机器派生读音保留独立研究标记。正式准入脚本继续退出 2，预登记、来源与授权、独立 Gold、全局分区、独立封存和参数冻结均未满足。正式 Top-1、Top-5、MRR 为 null。 [现有人工工作流](../round-37/integration-round37-data-resources.md) · [正式准入规则](../../../config/evaluation/language-readiness-v1.json)

| 责任 | 具体输入或可立即完成的操作 |
| --- | --- |
| 项目负责人 | 从已存在的审核包分发两个独立审核槽，登记允许使用及交接的授权，指定独立仲裁人和 heldout 保管者 |
| 真实作者与审核员 | 提供来源家族独立且明确授权可用于评估的真实输入意图、拼音、允许输出和按键轨迹。两位审核员分别签署引用确定 SHA 的决定 |
| 独立保管者 | 登记可核验的来源和近重复隔离，封存真实目标，记录封存版本与访问权限，参数冻结前保持目标正文独立 |
| 语料与模型权利方 | 提供作者、时间、地域、译文方向和分发范围，核实正文与派生频率、词性／语义和模型权利 |
| 可由工程完成 | 固定原件及工具 SHA、复跑泄漏和分区检查、验证审核原件及参数冻结，按固定步骤准备可重放独立评估 |

本轮保持原冻结 480 条。补充词典、正式词频、人工 Gold、语义和模型许可分别审查。正式准入与 229 项审核已在实施提交单独重跑。原始命令、原文和退出码见 .local/round21-runs/round38-formal-language-exact 与 .local/round21-runs/round38-reading-review-exact。

## 228 项派生读音运行时对照

以实际候选帧、原字形和核心 Applied 收集结果。基础词典与含 3,810 条的补充词典分别执行两个顺序。额外资源覆盖 3,643 个字形。独立音节推导保留 1 条不可回放和所有待人工审核样本。

| 策略 | 数据层 | 次序 | Applied | 前十 | 按键数 | 按键 P95（ms） |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| stable | base | 1 | 0 | 0 | 7833 | 1.637 |
| stable | supplement | 1 | 0 | 0 | 7833 | 1.906 |
| stable | supplement | 2 | 0 | 0 | 7833 | 2.158 |
| stable | base | 2 | 0 | 0 | 7833 | 1.881 |
| deep-unified | base | 1 | 0 | 0 | 7833 | 1.609 |
| deep-unified | supplement | 1 | 75 | 73 | 7833 | 1.835 |
| deep-unified | supplement | 2 | 75 | 73 | 7833 | 1.899 |
| deep-unified | base | 2 | 0 | 0 | 7833 | 1.708 |

| 策略 | 帧发生变化 | 新增目标 | 退出目标 | 新增非目标 | 被挤出正文 |
| --- | ---: | ---: | ---: | ---: | ---: |
| stable | 0 | 0 | 0 | 0 | 0 |
| deep-unified | 183 | 75 | 0 | 929 | 1404 |

原字形及全部候选逐案写入 .local/round38-readings-runtime。词典切换、回退及用户代次由独立资源专项检查。读音回放用于覆盖及资源研究，正式中文准确率保持 null。

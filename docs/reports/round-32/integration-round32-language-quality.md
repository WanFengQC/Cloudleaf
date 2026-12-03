# Cloudleaf Round 32 中文输入质量诊断

状态：已用 Round 31 最终 Windows CI 工件重放全部 27 条开发工作表。整句研究显示字符上下文可以恢复部分候选，词语重排和补充词库仍存在退化，未达到默认引擎切换门禁。正式 Top-1、Top-5、MRR 均为 `null`。

## 精确基线和取证

- 最终提交 `d7d1cb9bc40b7ae18e87d50537e8792be95d2da4`，实现提交 `9d1e0ffc1cc5ca2f8065dcb1dd8c5a321be7006a`。[Windows CI 原始工件](https://github.com/WanFengQC/Cloudleaf/actions/runs/46338107371)
- Windows ZIP `0c95caf55fa397779694920401fe3c9da0aa5f2ff56d094957a27c8cfe2adbb1`，完整 ZIP CRC 和成员 SHA 均已核对。工作表未修改，SHA-256 `b2949ee18081a3de62052838e588058f79fe854bc14978d7d3ee66e6e2ad1f89`，全部 27 条仍为开发可见的合成拟议答案。
- 固定基础词典（123,544 条）`03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431`，默认 lexical `36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5`。基础 Witten–Bell `516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b`，词语最少词元分词模型 `f8062a4a8e456135840b9df51857c84e3ea3f16f59ced4f9dc85a5bd19fade3a`。
- 研究补充层追加 3,810 条并保留基础文件字节前缀，合并词典 `c9ab8b56b9d960091a1c39c37b7c1df7882ff50de2a64767174af8f4244c219f`。补充词模型 `b364bb92876ec5b485c89e378e6569d09fce403cf3b0658c67235c971968369f`。补充层保留 `research_only`，重绑定字符模型的训练计数不变。生产词频缺失保持 `unknown`。
- 六组重放命令由 `.local/r32_language_review.py` 保存，退出码均为 0。原始事件、输入和候选帧在 `.local/round32-language-review-r31/`。归档 `scheme_trace.exe` 的 SHA-256 为 `c4bcc46eb83871345bfca987d7416d4dd1775090a268b3ca369a6e97eb94e56f`。观察 JSON SHA-256 为 `ac84825c282080c4290daef8dca2d89ec842bcbbf7c335944d670814db184827f`，Round 30/31 逐案比较 SHA-256 为 `d94a1215450608e1b6594aa06493832363d9d6312ec57035efd899814e7d45e3`。
- 研究使用同一 ZIP 的 `recall_diagnose.exe` `9c1ddd4f0e37594698592223e9616be2aede5921c89893321776d808b7e68cd4`、`language_audit.exe` `22c2d845e9f39db7360086ac8fa426b3fedeb65bbb647b955c14c595ccefa4d3`、`research_rank.exe` `3551501717ef7eee163138c18a3cd45c6fae24dedd925558c628783e0b845f6d`。运行 `python -X utf8 .local/round32_language_layers.py` 共 19 个轨迹变体 × 2 个数据绑定。八条子命令全部返回 0，统一夹具、候选原序、预算和退出码保存于 `.local/round32-language-layers/`。研究摘要 SHA-256 `28bc038290b137a3af74c6d801b9e949c4d16dcc921c37f4ef4d1a4f8671fc5e`。计时属普通本机运行，性能门禁以专门对照报告为准。

## 27 条完整重放

拼音列保留原始工作表标签。长横线代表拟议答案在当时的候选帧中缺席。混排行按每个拟议答案独立重放 Enter，记录与答案相等、与原始按键相等两个条件。其他方案的归档 `scheme_trace` 输出候选帧，选词提交另见交互证据。所有 27 条观察与 Round 30 历史观察相同。

| ID | 方案 | 按键 | 工作表拼音 | 拟议答案及排名 | 混排 Enter |
| --- | --- | --- | --- | --- | --- |
| 01 | 全拼 | `menkouyouyibalansan` | men kou you yi ba lan san | 门口有一把蓝伞 — | |
| 02 | 全拼 | `mingzaojidedaifan` | ming zao ji de dai fan | 明早记得带饭 — | |
| 03 | 全拼 | `qingxianheduifukuanzhanghu` | qing xian he dui fu kuan zhang hu | 请先核对付款账户 —、请先核对付款帐户 — | |
| 04 | 全拼 | `qingyuzhouwutijiaobaojia` | qing yu zhou wu ti jiao bao jia | 请于周五提交报价 — | |
| 05 | 全拼 | `zuowei` | zuo wei | 座位 2 | |
| 06 | 全拼 | `zuowei` | zuo wei | 作为 1 | |
| 07 | 全拼 | `qianming` | qian ming | 签名 1 | |
| 08 | 全拼 | `qianming` | qian ming | 千名 4 | |
| 09 | 全拼 | `yinhanghangzhang` | yin hang hang zhang | 银行行长 1 | |
| 10 | 全拼 | `xingcheng` | xing cheng | 行程 2 | |
| 11 | 全拼 | `chongxinshengcheng` | chong xin sheng cheng | 重新生成 1 | |
| 12 | 简拼 | `hddh` | hui da dian hua | 回打电话 — | |
| 13 | 简拼混输 | `shoujk` | shou ji qi（原标） | 手机壳 2 | |
| 14 | 简拼混输 | `shangfj` | shang fei ji | 上飞机 4 | |
| 15 | 小鹤双拼 | `pkan` | ping an | 平安 1 | |
| 16 | 小鹤双拼 | `iyfg` | chun feng | 春风 1 | |
| 17 | 纠错 | `paio` | piao | 票 — | |
| 18 | 纠错 | `xiangfa` | xiang fa | 想法 1 | |
| 19 | n/l 模糊 | `lali` | na li | 哪里 — | |
| 20 | 全拼 | `xucheng` | xu cheng | 许澄 — | |
| 21 | 混排 | `bailingQ7` | bai ling | 白翎Q7 — | 答案否、原键否 |
| 22 | 混排 | `baocunCSVwenjian` | bao cun wen jian | 保存CSV文件 1、保存 CSV 文件 — | 采用无空格结果 |
| 23 | 混排 | `tiandaoETA` | tian dao | 填到ETA 5 | 答案否、原键否 |
| 24 | 混排 | `128.50yuan` | yuan | 128.50元 —、128.50 元 — | 原键 |
| 25 | 混排 | `jingzhong2.75kg` | jing zhong | 净重2.75kg —、净重 2.75 kg — | 原键 |
| 26 | 混排 | `chaxunZX-42` | cha xun | 查询ZX-42 —、查询 ZX-42 — | 原键 |
| 27 | 混排 | `https://Example.net:8443/Prep?Q=2#Part` | — | 原网址 1 | 答案与原键相同 |

在 27 条中有 15 条至少一个拟议答案出现在候选帧，9 条有一个排第 1。分母保留两个同键异意图对、多个输出格式和网址字面提交。每条具体输入意图来自[原工作表](../../acceptance/round31-ime-review/worksheet.json)，重放未重新指定允许答案或意图。实际核心交互对照证实 review-21 已有首选提交且正文与拟议答案不同，review-23 则属于“目标存在但 Enter 取首选”的 `interaction-contract` 与中文排序问题。后三条的字面回执说明当时的整串候选未被采用，可参考 [混排诊断及变更](integration-round32-mixed-input.md)。

### review-13 勘误

手机壳读 `shǒu jī ké`，简拼混输仍是 `shoujk`。原 `shou ji qi` 属于 `invalid-review-label`。全拼对照的严格读音检查返回不匹配；宽松词格仍保留前缀解释，不能为原拼音标注提供规范依据。保持原件，登记本条勘误。原键在默认帧第 2，规范全拼 `shoujike` 在两种词典的 lexical 对照均第 1，错误标注对应的全拼第 1 为“收集其”，目标缺席。固定词典已含“手机壳 / shou ji ke”和“壳 / ke、qiao”。[教育部 GF 0015—2010，第 107 页第 1749 项](https://www.moe.gov.cn/jyb_sjzl/ziliao/A19/201010/W020220124393643101738.pdf) · [CC-CEDICT 手机壳词条](https://www.mdbg.net/chinese/dictionary?page=worddict&wdqb=%E6%89%8B%E6%9C%BA%E5%A3%B3&wdrst=0)

## A–H 分层检查

A 检查原按键和规范全拼。B 检查两份词典的逐字读音和缺词。C 使用真实 Rust 词格，求完全覆盖目标的路径数及一条词条 ID 见证。D 单列图预算。E 检查图展开、驻留上限和 50 个去重正文候选的边界。F 单列状态合并、去重和分词竞争是否有实证。G/H 分别检查显示边界和有界候选的精确名次。表内的结构池和字符池使用单独配置，候选存在于该池即不代表存在于生产 lexical 帧。

| 目标 | A 拼音 | B 词典和读音（两层） | C、D 词格 | E、F 搜索 | G、H 名次及分类 |
| --- | --- | --- | --- | --- | --- | --- |
| 门口有一把蓝伞 | 全拼可解释 | “门口”和全部字符有读音，“一把”“蓝伞”无独立记录 | 两层均有 24 条目标路径，图预算 None | 基础结构 50 条精确池缺席，字符因评分变化入池，无预算失败；无状态合并丢失证据 | 生产缺席，基础字符第 2、Beam 第 1，归为 `missing-word`、`ranking-error` |
| 明早记得带饭 | 全拼合法，`de` 轻声按键不另编码 | “明早”“记得”和全部字符有读音，“带饭”无独立记录 | 两层均 12 条，图预算 None | 基础结构及精确字符池均求满 50、目标缺席；有界 Context Beam 收回，补充层 Beam 再丢失；没有证据归咎状态合并或正文去重 | 生产缺席，基础 Beam 第 29；`missing-word`、`ranking-error`，Beam 退化机制 `undetermined` |
| 请先核对付款账户 | 全拼可解释 | “核对”“付款”“账户/帐户”齐全；“请先”由两字覆盖 | 两层均 22 条，图预算 None | 基础字符精确池完成，补充层 exact 达 50,000 驻留上限；未发现状态合并丢失证据 | 生产缺席，基础字符第 11、Beam 第 10；`missing-word`、`ranking-error`，补充层 `search-pruning` |
| 请于周五提交报价 | 全拼可解释 | “周五”“提交”“报价”齐全；“请于”由两字覆盖 | 两层均 48 条，图预算 None | 基础字符 exact 在 81,196 次展开达到 50,000 驻留上限并返回空池。两层结构精确池各 50 条仍无目标 | 生产与全部本轮方案缺席；`missing-word`、`ranking-error`、`search-pruning` |
| 回打电话 | 原简拼 `hddh` 有合法目标路径；并列对照 `huidadianhua` | “电话”和全部字符具备读音，“回打”无独立记录 | 全拼两层均 28 条、图预算 None。简拼可达探针为 yes | 基础简拼 exact 完成 50 条，目标缺席。Interleaved 展开预算耗尽，不能还原其无预算排序；不存在正文去重丢失证据 | 生产简拼缺席，全拼 lexical 第 3，基础字符第 3、补充层第 7；`missing-word`、`ranking-error`，中途预算和完整召回分开记录 |
| 许澄 | 全拼可解释 | “许 / xu”“澄 / cheng、deng”均有；无“许澄”独立记录 | 两层均 6 条，图预算 None | 基础结构及字符精确池各 50，目标均缺席；Interleaved 达展开预算 | 生产与研究候选均缺席；`missing-word`、`ranking-error`。本案的专名词条只可用来诊断，禁止根据拟议答案补词 |

六条拥有字符覆盖和同拼音目标路径，因此无 `missing-character`、`missing-pronunciation` 或 `unreachable-path` 的证据。对五条原全拼和一个全拼对照，图预算均为 None，无 `graph-truncation` 证据。简拼在独立研究图已到达。缺少直接词条不妨碍合法组合。要将缺席归因于去重或状态合并，需给出不同分词同正文在同一评分和预算下的最小反例，本轮观察无法支持这一结论。

## 独立排序对照

生产使用当前 lexical 帧。后六列为研究，实际按键相同（回打电话这一行使用简拼）；每格为基础/补充名次。字符 +1 为直接候选列表、K10；其余采用上限 K50。Word 和支持度重排只调整已生成的字符池，Interleaved 和 Context Beam 可改变候选池。数字大于 10 仅说明研究池可达。— 表示对应池未返回，达到明确预算的情况保留在原始 `RUN` 记录中。

| 目标 | 生产 | 字符 +1 | 字符 Witten–Bell | 词级重排 | 受限支持重排 | Interleaved | Context Beam |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 门口有一把蓝伞 | — | 1/1 | 2/2 | 15/38 | 2/2 | 3/3 | 1/1 |
| 明早记得带饭 | — | —/— | —/— | —/— | —/— | —/— | 29/— |
| 请先核对付款账户 | — | —/— | 11/— | 30/— | 11/— | 11/— | 10/— |
| 请于周五提交报价 | — | —/— | —/— | —/— | —/— | —/— | —/— |
| 回打电话（简拼） | — | —/— | —/— | —/— | —/— | —/— | —/— |
| 许澄 | — | —/— | —/— | —/— | —/— | —/— | —/— |

研究路径已有具体收回案例：“有一把蓝伞”的单字组合和“请先核对”的礼貌祈使句能获字符上下文修复。无约束词语重排把池内第 2 降到第 15 或第 38，支持度限制保持第 2。句首 `qingyu` 的生产首选“情欲周五提交报价”展示跨词语搭配不足，精确字符方案又受驻留限制。补充层保留六案对应的合法全拼路径数，却扩大边竞争：例如“请先核对付款账户”从 1,665 增至 2,104 条边。该层还使“明早记得带饭”原本可见的 Beam 第 29 消失。上述退化阻止切换生产默认值，且与 [Round 24](../round-24/integration/integration-round24-language-quality.md) 和 [Round 25](../round-25/integration-round25-language-quality.md) 的历史警示一致。

### 同键异意图与句内语境

无前文输入中，`zuowei` 的“作为 / 座位”是 1 / 2，`qianming` 的“签名 / 千名”是 1 / 4，两个目标均可选。上下文对照为同一次组合里的人工提出短句，未取宿主应用的前文。

Round 32 实现 `4a55598685ace2aef6737193d2f70188599553cd` 的无窗口按键重放返回 0。四项无导航 Enter 分别提交“作为、作为、签名、签名”；按当前帧明确选中四个目标均提交对应目标并提供词条选择证据。字面提交保留原键且无选词证据。review-23 无导航 Enter 提交“天道ETA”，通过导航确认或激活第五项提交“填到ETA”，字面确认提交 `tiandaoETA`，旧 revision 返回 `StaleCandidate`。回执在 `.local/round32-mixed-actions-exact/candidate/result.json`，原始 stdout SHA-256 `1180f84b71a6b1d2aaab6c0d9238a9ea9fd11e630f5567e2f2a027246bd2b6b7`。

| 上下文 | lexical | 基础字符 K50 | 基础受限重排 | 补充字符 K50 | 补充受限重排 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 选择一个座位 | 2 | 1 | 1 | 4 | 5 |
| 作为代表 | 1 | 1 | 1 | 1 | 1 |
| 请签名 | 3 | 1 | 1 | 4 | 4 |
| 一千名学生 | — | 1 | 1 | 5 | 5 |

这些短句显示基础字符模型识别了相应句内语境；“选择一个作为”“清签名”“一签名学生”仍是 lexical 首选。源代码将研究词语路径的初始状态绑定到句首，宿主跨次提交的前文未接入该排序，不能据此判断跨提交效果。仅因两个同键目标共享输入而要求两者都在无上下文时排第一，会把标签冲突误判为排序回归。

### 明确选词后的本地学习

在四份互相隔离、位于 Git 外的空白临时档中，按现有 revision 和候选 ID 选取相应文字。每次核对提交 ID、词条指纹与候选全文，向真实核心注入 `Applied` 回执，再测试 Windows 独立宿主所用的可信来源存储分支。带 `Simulation` 来源的事件和同一 token 的重复事件均拒绝，每份档案在保存四次后通过真实 `Store` 重新打开验证。没有写入正式用户档案或操作桌面。

| 目标 | 初始 | 一次选取 | 两次选取 | 三次 / 四次 | 重开后 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 座位 | 2 | 2 | 1 | 1 / 1 | 1 |
| 作为 | 1 | 1 | 1 | 1 / 1 | 1 |
| 签名 | 1 | 1 | 1 | 1 / 1 | 1 |
| 千名 | 4 | 4 | 1 | 1 / 1 | 1 |

运行 `python -X utf8 .local/round32_learning.py`。固定 Round 31 实现源上的 cargo locked/offline、thin LTO 链接、临时目录回放均返回 0；二进制 SHA-256 `c3449990e3c8793d1e694d499e78b07d2b3d12b0c491d57f75014836855cb3f9`。四档共 16 次，用相同固定词典和 lexical 信号。回放日志 SHA-256 `b53681d04fffc1ab0961a2677da36b8fd8e66f25086f795329a0a8379e79d29e`，源码、工具链命令、依赖库和数据绑定存于 `.local/round32-language-learning-final/`。初次链接缺少既有 thin LTO 选项，原始 LNK1107 日志留在 `.local/round32-language-learning-replay/`；首次回放将临时词库放在 Git 树下，真实 `Store` 拒绝后改用系统临时目录，拒绝证据保存在同一最终取证目录的 `replay.stderr.txt`。

## 门禁

正式人工 gold、批准来源、全局来源家族隔离和真实审核仍缺件。现有 Tatoeba 词语统计来自固定研究训练集，生产 token frequency、document frequency 和 Zipf 均保持 `null`。CC-CEDICT、Unihan 权限只覆盖已批准范围。维基新闻属于已有评估对照，Godot 和 UN 候选尚无正式项目准入。本轮使用固定本地工件进行可重放研究，新增外部语料、生产词频和默认模型切换均为 0。[资料来源及许可](../round-24/integration/integration-round24-data-resources.md)

A–H 六案和原工作表是开发证据，不能进入独立 heldout。真实 Windows 桌面仍为 `not-run/user-paused`。IME 真实人员、授权与独立数据未到位，正式语言验收保持关闭。

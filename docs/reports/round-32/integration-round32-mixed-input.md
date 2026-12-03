# Round 32 混排、纠错与提交开发审计

## 改动与验证范围

- `docs/input-behavior.md` 补充混排默认设置、Enter、显式原文动作、候选导航、尾部 Space，以及小数和连字符的字面边界。先记录契约，再运行失败测试和实现修复。
- `crates/cloudleaf-input/src/mixed.rs` 修复混排规划对标点的一律回退。仅允许数字串内部的单一小数点和两侧均为 ASCII 大写字母或数字的连字符进入混排规划。字面范围沿用原文的 UTF-8 字节范围。受保护的 URL、邮箱等仍先走整段字面路径。
- `crates/cloudleaf-input/tests/mixed_input.rs` 新增小数前导零与末尾零、汉字区间、大小写、SKU、受保护原文与真实候选事务的回归。测试经按键进入 `InputEngine`，使用候选修订、候选 ID 与宿主确认事件。
- `tools/performance/round32_mixed_actions.rs` 使用相同固定词典与 lexical 资源回放审阅动作。工具另打印 K=50 的搜索诊断和整段词条边，仅展示帧仍按 K=10。所有新增资源均在输入前加载。

`cargo test -p cloudleaf-input --test mixed_input --locked --offline` 在旧生产代码上返回 101，12 个用例中 11 通过。失败用例在输入 `nihao002.750kg` 后收到 `nihao002.750kg`，期望 `你好002.750kg`。同一命令在实现修复后返回 0，12/12 通过。相应命令、返回码与完整日志存于 `.local/round21-runs/round32-mixed-{red,green}/`。Release 独立编译命令 `cargo build -p cloudleaf-input --examples --release --locked --offline -j2` 返回 0，证据在 `.local/round21-runs/round32-mixed-release/`。

## 固定资源

| 来源 | 身份 |
| --- | --- |
| Round 31 对照实现 | `9d1e0ffc1cc5ca2f8065dcb1dd8c5a321be7006a` |
| 审阅工作表 SHA-256 | `b2949ee18081a3de62052838e588058f79fe854bc14978d7d3ee66e6e2ad1f89` |
| runtime SHA-256 | `03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431` |
| lexical SHA-256 | `36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5` |

## 边界规则

小数点须位于两个 ASCII 数字之间，同一个连续数字串最多一个点。紧邻大写或数字的连字符原样保留。句点有其他邻接、同一数字串出现多个点、邮箱、路径、带协议链接或带代码标点的字符串继续整段保护。中文候选须有实际词条可达区间。单独的 SKU、URL、邮箱、路径与代码用原文字面候选或原文回退。金额和计量单位按已有中文边界及候选行为处理。转换不插入翻译，也不改变下游提交事务。

## 纠错与模糊音契约

纠错需显式启用。当前支持一处漏键、多键、近键替换或相邻交换，配置默认上限分别为一次编辑、32 个输入字节及 128 条额外解释弧。普通全拼词条的精确解释仍参与排序。任意声母和韵母替换属于能力缺口。已配置的模糊音支持 z/zh、c/ch、s/sh、n/l、in/ing、en/eng、an/ang，使用显式方向。单次纠错、模糊音与零修改分段的候选竞争用于诊断召回与排序；本轮混排修正未改变编辑代价、打分及纠错设置默认值。

## 实际词典重放

公开工作表中混排 7 条的同源对照如下。名次是显示帧内的第几个候选，空白以「未出现」标识。

| 记录 | 目标 | Round 31 名次 | Round 32 名次 | Round 32 普通 Enter 宿主确认 |
| --- | --- | --- | --- | --- |
| review-21 | 白翎Q7 | 未出现 | 未出现 | 白领Q7 |
| review-22 | 保存CSV文件 | 1 | 1 | 保存CSV文件 |
| review-23 | 填到ETA | 5 | 5 | 天道ETA |
| review-24 | 128.50元 | 未出现 | 1 | 128.50元 |
| review-25 | 净重2.75kg | 未出现 | 3 | 警钟2.75kg |
| review-26 | 查询ZX-42 | 未出现 | 1 | 查询ZX-42 |
| review-27 | https://Example.net:8443/Prep?Q=2#Part | 1 | 1 | https://Example.net:8443/Prep?Q=2#Part |

混排边界修复使三条样例从整段原文回退转为带中文区间的候选。review-21 仍缺目标，review-25 仍需用户选第三项。原文显式动作在这七条均提交原始按键文本，来源词条数为零。另验证了小数前导零、末尾零、连续大写和标记型号。IP、域名、邮箱和代码保留原文，确认后无词条学习证据。历史 68 条另作冻结证据。

review-23 当前帧开始高亮第一位。宿主通过 `CommitSucceeded` 确认以下实际结果。

| 动作 | 结果 | 选词来源条目数 |
| --- | --- | --- |
| 普通 Enter | 提交 `天道ETA` | 1 |
| 当前修订显式原文动作 `confirm_literal` | 提交 `tiandaoETA` | 0 |
| 在候选列表查找原文并尝试以 Enter 确认 | 当前 10 个候选均为中英混排结果，原文行未进入显示帧，此动作无可选择行 | 0 |
| Space | 提交 `天道ETA` 并附加一个 ASCII 空格 | 1 |
| 按 Down 进入候选导航，再按 5 | 提交 `填到ETA` | 2 |
| 按四次 Down，再按 Enter | 提交 `填到ETA` | 2 |
| 退格后选择原帧第五个候选 ID | `StaleCandidate`，保持新组合 `tiandaoET`，无提交 | 0 |
| Escape | 清空组合，取消且无提交 | 0 |

Enter 沿用高亮候选契约。平台无关的 `confirm_literal` 已执行并得到宿主确认。当前 Windows 适配器未绑定该接口，且满帧时原文可能没有可导航的行，显式原文动作在真实输入场景的可达性仍待补齐。第一次探针把原文行当作必然存在并返回 101，拦截发生在显式原文成功之后，原始输出保留于 `.local/round32-mixed-actions-proof/baseline/`。重新运行直接报告 `NotInFrame` 并继续重放其他行为。

同输入同音诊断中，review-05/06 的座位/作为排名分别为 2/1，review-07/08 的签名/千名排名分别为 1/4。四条通过当前帧修订和目标候选 ID 选词并取得确认。相同输入的普通 Enter 分别提交高亮的作为和签名。

## 纠错诊断与未关闭项

| 记录及对照 | K=10 实际候选帧 | 诊断 K=50 与边证据 | 分类 |
| --- | --- | --- | --- |
| review-17，纠错开启的 `paio` | 票未出现，Enter 提交派哦 | 票未出现，没有对应整段词条边，预算正常 | 相邻交换规则支持这两个字母，但 `complete_exact` 判定 `pai+o` 可完整解释。在该保护规则下解释器不生成纠错弧，属于当前准入边界 |
| review-17 对照 | 关闭纠错的 `paio` 保持派哦首位；纠错开启的正确输入 `piao` 票为首位 | 正确拼写有整段零编辑边，预算正常 | 保留正常原音输入 |
| review-18，纠错开启的 `xiangfa` | 想法第 1，Enter 确认该候选 | 第 1，零编辑整段词条边 | 关闭纠错时仍第 1 |
| review-19，双向 n/l 开启的 `lali` | 哪里未出现，Enter 提交拉力 | 哪里未出现，但图已有两个整段词条边，各含 `fuzzy-n-l-v1` 及一个模糊音代价，无预算耗尽 | 进入图后未达到当前 lexical 候选池，属于排序竞争 |
| review-19 对照 | 关闭 n/l 时拉力仍为首位；正确输入 `nali` 的哪里列第 2 | 关闭 n/l 后无哪里整段词条边，正确输入为 K=50 第 2，零编辑零模糊边 | 已验证功能开关及正常输入控制 |

完整合法读音优先规则定义在 `crates/cloudleaf-pinyin/src/scheme.rs` 的 `complete_exact` 与 `correction_arcs` 调用处。任意声母或韵母替换没有通用规则。一处错误的近键替换、漏键、多键及交换范围随配置生效。n/l 等设定的模糊音路径依现有代价竞争，本轮未扩大纠错准入，未调整权重。若后续评估允许纠错与完整零编辑分段并行，需要先测正常全拼退化和解释预算，再决定使用方式。本轮没有独立 gold，以上开发案例仅提供行为证据。

## 回执与复放

- 动作探针基线及候选的四条编译、执行命令均返回 0。命令、已解析的资源文件、Rust 工具链路径、标准输出与错误输出见 `.local/round32-mixed-actions-final/{baseline-link,baseline,candidate-link,candidate}/result.json`，聚合见 `.local/round32-mixed-actions-final/summary.json`。探针链接自保存的 Round 31 Release 库及本轮混排专项 Release 库，候选的源码改动身份由 `.local/round21-runs/round32-mixed-release/result.json` 绑定，当时的混排源码 SHA-256 为 `00ef627bf7a1fe55075be7704e18301b50d0445adc4ba4b456edb42d8c59fd69`。探针执行时记录的工作区 HEAD 与实际链接的专项 Release 分别在执行回执和编译回执中，用于区分审阅现场与二进制构建来源。
- Rust 探针 SHA-256 `9aac8cb263511f79ba75bf7977ddde5dda04b0d7d06d11a38eef57fdff0ab938`，控制及公开样例 TSV SHA-256 `4f9563ad00e1db5750ddac9f29abac8ae168bf78135b5334aa0fa8a159bbea3b`。基线探针二进制 SHA-256 `2a039b5107acf5102d9a89a57c9aeb87aee1f748b443bbde570a514b0ef38f82`，候选 `07bcab4518d2c5c33fee12404a8a234941f2c1979d84643b721ebed373a1ff6e`。
- 数据恒定的早期历史回放使用 `mixed_input_trace.exe --round28`，原始冻结输入 SHA-256 `1fbca98904b72fa820ca25c5900e714c054a67cf826fc490cd133d91b1849730`。回放由 `.local/round21-runs/round32-mixed-early-68/` 记录。先验证 1,676 行、933 个事件及 68 条样本的原始摘要，再仅将 EVENT 的计时字段归一化，候选和动作等记录逐行相同，差异为 0。两侧 Top-1 55/68、Top-10 66/68，计入全部原有未命中。
- 宿主确认由输入核心事件重放。Windows 桌面、真实应用、TSF 和普通用户访问原文动作未在本专项执行。最终综合提交、完整 CI 与其他专项证据见本轮总报告。

## 最终实现复验

以同一探针从精确实现提交 `4a55598685ace2aef6737193d2f70188599553cd` 的独立 Release 归档重新链接并运行。基线 262 行、本轮 316 行分别与先前同版本的完整动作结果逐行一致。两侧链接和回放均返回 0，原始记录 `.local/round32-mixed-actions-exact`，汇总 SHA-256 `d73fdb7bf9c822e7dea837fa568dce60e35478608c648328adc3750df6e64d13`。

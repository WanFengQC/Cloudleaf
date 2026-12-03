# Round 38 中英离线翻译

- 提前停止反例、修正和同提交双向验证为 done。
- 翻译质量为 partial，正式独立人工以及断网产品验收为 blocked。
- M2M-100 固定材料核对为 done，权重下载、转换和实际双向推理为 not-run。

## 提前终止反例与修复

在旧算法中，若已完成短译文的归一化分数优于当前活跃路径，提前停止。保留的可穷举测试只含两条合法完成路径。旧分支返回 token `[1]`，完整树最优完成为 `[1, 2, 2, 2, 2]`。原始失败回执为 `.local/round21-runs/round38-marian-beam-reproduced`，测试返回 101。修复后 `round38-marian-beam-check` 返回 0。途中例程误用了方向枚举成员，编译失败原文保留在 `round38-marian-beam-fixed`。

对宽度 2 的活动前沿，累积对数概率为非正数。后续经 log-softmax 得到的分数增量不大于零，且最后一步需要 EOS，译文最多占 `limit - 1` 个 token。将当前分数除以最大合法长度的归一化因子得到乐观上界，完成译文须严格超过上界才允许停止。严格比较保留分数相同的词序判定。修正臂单独保留合法 EOS，短表剪枝仍限宽。无提前终止研究臂从同一宽度、EOS 及生成上限继续。机械测试复核有限 EOS、平局、到达生成上限、取消和分支缓存状态。结论仅适用于这两个宽度 2 研究臂的前沿。

显式 `--audit-greedy` 先保留 Greedy 原译。现有检查器命中可核验的数字、单位、时间、URL、版本、文件名或代码标识风险时，最多再解码一次。两次计算共用不超过 8 秒的截止与取消令牌。备选宽度为 2，限制 96 个生成位置，在剩余不足 250 ms 时跳过，模型随该进程单次载入。备用的结构风险严格子集仅表示可核验风险减少，原文、原译、备选和异常均保留供审阅。检查器不提供模型单调对齐或语义漏译证明。Greedy 默认、在线显式配置和原有提交事务保持。

## 固定双向实测

精确 Release 例程使用 `cargo build -p cloudleaf-offline --example offline_translate --release --locked --offline`。在仓库根目录用 `python -X utf8 .local/r38_marian_replay.py EXE OUTPUT BUILD_RECEIPT` 重放，后两项要求新证据目录和已成功的同提交构建回执。两次次序独立启动进程。

实现 `4e5622d4247c083adde8a8adae7c0262bbb485b8`，Windows x86_64，固定双向模型，4 个计算线程。执行顺序为 Greedy → 原 Beam → 安全上界，再按反向顺序重复。最后一次审计单独记录。每组同样 63 条真实整句，中→英 32、英→中 31。51 条原完整性控制的逐项投影一致。

| 模式 | 真实成功 | 需结构审查 | P50／P95／P99／Max ms | 解码评估／生成步 | WS／Private B（峰值） |
| --- | ---: | ---: | --- | ---: | ---: |
| greedy-1 | 63／63 | 46 | 474.892／742.139／1,075.755／1,075.755 | 1,382／1,382 | 1,003,872,256／694,587,392 |
| legacy-1 | 63／63 | 50 | 814.789／1,555.951／1,801.031／1,801.031 | 2,573／1,245 | 1,003,552,768／696,467,456 |
| bound-1 | 63／63 | 51 | 1,644.869／2,750.177／3,560.554／3,560.554 | 5,025／1,149 | 1,003,585,536／699,043,840 |
| bound-2 | 63／63 | 51 | 1,603.193／2,766.146／3,527.651／3,527.651 | 5,025／1,149 | 1,003,560,960／699,023,360 |
| legacy-2 | 63／63 | 50 | 832.688／1,507.916／1,769.661／1,769.661 | 2,573／1,245 | 1,003,597,824／696,537,088 |
| greedy-2 | 63／63 | 46 | 431.959／892.154／1,029.371／1,029.371 | 1,382／1,382 | 1,003,536,384／694,542,336 |
| audit | 63／63 | 46 | 443.216／861.116／1,053.123／1,053.123 | 1,382／1,382 | 1,003,646,976／697,589,760 |

| 模式 | 中→英成功／结构审查 | 英→中成功／结构审查 | 停止原因及计数 |
| --- | ---: | ---: | --- |
| greedy-1 | 32／22 | 31／24 | eos 63 |
| legacy-1 | 32／23 | 31／27 | legacy-early-stop 63 |
| bound-1 | 32／24 | 31／27 | proven-bound 63 |
| bound-2 | 32／24 | 31／27 | proven-bound 63 |
| legacy-2 | 32／23 | 31／27 | legacy-early-stop 63 |
| greedy-2 | 32／22 | 31／24 | eos 63 |
| audit | 32／22 | 31／24 | eos 63 |

两种次序的输出／分数／EOS 原因投影差异为 greedy 0, legacy 0, bound 0。Greedy 与 Round 37 存档原译差异 0 条。修正 Beam 与原 Beam 原译相差 8 条。审计分布为 generated 22，no-concrete-trigger 41，存在确定结构风险严格减少的备用有 2 条。原译及未通过的各类结果继续保留。

逐案日志包含原输入、各臂原始模型输出、分数与停止原因、解码评估、生成步、耗时、完整性 findings 及每条回退结果。审计表内性能为原 Greedy 推理分位数，备选完整运行另见总进程时间和对应行统计。

| 案例 | 原 Beam 实际原译 | 安全上界实际新译 |
| --- | --- | --- |
| e06 | 蓝色箱子重12.5公斤,钢棒长30厘米。 | 蓝色箱子重12.5公斤,钢棒长30厘米。 |
| e12 | 从 https://example.com/releases | 从 https://example.com/releases/v1.2.3 中保存 |
| r25z01 | Please confirm the receipt address by Monday. | Please confirm the receipt address by Monday. |
| r25e05 | 新的接货日期是2027年1月19日上午7时05分。 | 新的接货日期是2027年1月19日上午7时05分。 |

e06 的箱子直立、r25z01 的确认后寄备件、r25e05 的下午 5 点关门，两个 Beam 都漏译，Greedy 三条均保留相应分句。e12 的安全上界臂恢复完整 URL，文件名及锁定工具版本的动作仍遗漏。停止条件与 EOS 准入一并修改，真实对照比较这两项的合并效果。

安全上界臂首序的解码评估从 2,573 增至 5,025 次，完整输出累计步从 1,245 降至 1,149。P95 从 1,555.951 ms 升至 2,750.177 ms，结构审查 50 增至 51。两项严格减少结构风险的备用是 zh01 与 zh09，原译和需要审阅的备选均保留。解码正确性反例已修复，正式翻译质量仍为 partial。

样本、逐对档案及每路输出、错误、返回码与 Windows 内存采样位于 `.local/round38-marian-matrix`。汇总 SHA-256 `4456c213977421edb1cded9798de480f49fdcfc3aca8da422873b3de8e094b45`，二进制 `3afb4343a5436fcc1ceae9f0ad25422dca4dd95cfa02ad79b6d433a7be8db7a6`，输入 `6da80ecf46e2f6e60575a35f006223946d5f3448a2eca850896b98d163d9e9f6`，模型目录 `f88a5f57513a0aaae3bbd659950adf042c8c8dde07736084cb951f61f22c7f0f`，重放脚本 `935e6b895d2d0399d0295d26726010ae7671ff52e4b95bf89a3943bde6425672`，逐对输出 `d5c4a48d7fd7fa45d34ac239898c9a34f15e8819a4a50c49162b964c4a3efc48`，Release 回执 `e95bc5feed73c1f52ec05e09d5c9af4fb435e1c4162c8b170054d98d801cbc0a`。

## 替代模型工程资格

M2M-100 418M 已检查官方固定 revision `55c2e61bbf05dfb8d7abccdc3fae6fc8512fd636`，保留模型卡、模型与生成配置、Tokenizer 配置、特殊词表配置、上游对象元数据及 SHA-256 于 `.local/round38-m2m-pinned-docs/receipt.json`。配置声明 `M2M100ForConditionalGeneration` 和 128,112 个词表项。训练来源说明为 CCMatrix 和 CCAligned。仓库元数据标记 MIT，固定文件列表缺独立许可文本。权重、语言字典及训练来源链的商业使用与再分发范围仍需明确。 [固定模型树](https://huggingface.co/facebook/m2m100_418M/tree/55c2e61bbf05dfb8d7abccdc3fae6fc8512fd636)

| 未下载的固定资产 | 字节 | 上游身份 |
| --- | ---: | --- |
| `pytorch_model.bin` | 1,935,796,948 | LFS SHA-256 `d907ea45e4e4b9db163382a6674f6218b3c59566fe06d77f4055c208b4e87ed1` |
| `sentencepiece.bpe.model` | 2,423,393 | LFS SHA-256 `d8f7c76ed2a5e0822be39f0a4f95a55eb19c78f4593ce609e2edbc2aea4d380a` |
| `vocab.json` | 3,708,092 | Git blob `380e263bf4efc45fa72251fb19336a9593307bc4` |

合计约 1.94 GB 下载。下一步需要批准将上述三项放入 Git 外的研发目录，并为转换依赖、原始权重和转换输出预留磁盘。固定 `CTranslate2 v4.8.0` 源码采用 MIT，官方 M2M-100 转换路径支持从本地模型目录转换，分别给 `zh` 和 `en` 添加有向目标语言前缀。该工具的 Windows wheel 需要 Visual C++ 运行时。实际选定的 Transformers、PyTorch、SentencePiece、量化发行物和随附 DLL 的许可证仍需单独登记，当前机器未安装这些候选工具。目标是先在 Git 外 CPU 环境离线转换和双向验证，哈希全部输入与输出。下载、实装、加载、推理及发行均未执行。 [转换路径](https://github.com/OpenNMT/CTranslate2/blob/v4.8.0/docs/guides/transformers.md#m2m-100) [转换工具许可证](https://github.com/OpenNMT/CTranslate2/blob/v4.8.0/LICENSE) [Windows 依赖](https://github.com/OpenNMT/CTranslate2/blob/v4.8.0/docs/installation.md)

MADLAD-400 保留固定量化候选及来源核验。NLLB 保留非商业许可隔离。 [Round 24 选型](../round-24/integration/integration-round24-model-selection.md)

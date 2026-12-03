# Round 36 读音证据和数据资源

版本化读音构建与双构建 **done**。多音消歧与可推出的运行时读音 **partial**。正式现代词频、独立保留集、人工 gold 和本轮派生资源分发 **blocked**。

## 证据资源

`scripts/build_round36_reading_evidence.py` 调用 `scripts/round36_reading_evidence.py`，使用已有发布验证器检查两份固定词典的事实层、运行时投影、清单、来源锁与许可。构建额外校验原 480 条开发记录、实际输入 TSV、前序预检、64 条失败与历史夹具和语料用途锁，产物只写本工作树 `.local`。历史词典 builder 指纹不纳入这两个新研究脚本。

原文及授权信息单列。词级证据优先，CC-CEDICT 字形配对仅使用同一来源记录中的明确关系。组合边对应原文标量区间，携带原字形、来源记录和词条 ID。不同分词而同一音节序列只保留优先路径，同一段的多条支持仍保留。按单字分段数、Unihan 分段数、使用明确配对的字符数和总分段数排序，再按音节与固定来源平局。动态规划每个后缀只留八条不同序列和一个溢出见证，独立计算任意证据路径的最短键长。词典间读音集合差异列为人工复核理由，允许真实多音与覆盖范围不同。

| 项目 | 实测 |
| --- | ---: |
| 保留原冻结条数／原实际输入／原缺读音／原超长 | 480／248／229／3 |
| 本轮原缺读音子集有完整词典证据路径 | 229／229 |
| 至少一条路径不超过 64 键 | 228／229 |
| 优先路径不超过 64 键 | 227／229 |
| 有至少两个不同音节序列 | 201 |
| 有八条以外的其他音节序列 | 62 |
| 有来源读音集合差异 | 198 |
| 待人工复核 | 229 |

原冻结样本 `r34-frozen-389` 任何完整证据路径最少 73 键。实际保留 1,146 条路径，其中 10 条包含以 Unihan 为主要证据的片段，224 个案例有 Unihan 支持记录。每例最优路径合计 689 段使用 CC-CEDICT 明确字形关系、1,093 段使用其原字形。Round 35 的 Unihan 独立对照测得多音限内 174 条。本轮同时保留多个精确词级及明确配对来源，201 属另一证据集合。词典读音路径由机器推导，冻结用例及真实用户输入意图保持原身份。未将新增音节组合输入正式词库或并入冻结 480 条质量口径。

## 来源与用途

固定 CC-CEDICT 镜像保持既有读音和词头范围，使用 CC BY-SA 4.0，保留署名、修改说明及相同方式共享要求。Unihan 17.0.0 保持 Unicode-3.0，保留版权和许可，`kMandarin` 仅作有限单字证据。两份固定释放版本分别为 123,544 和 44,431 条，运行时校验后的原始来源与许可 SHA 在双构建回执。冻结原文使用 Tatoeba 现有本机研究许可和逐条来源 URL，原作者身份和未来分发条件仍需审核。本轮派生资源不分发。[来源审查](../../../data/sources/source-review.jsonl) · [固定研究语料锁](../../../config/language/round23-research-corpora.json)

现代词频继续 `unknown`。历史固定 Google Books Ngrams 研究分区的原件及 totalcounts 摘要分别为 `6ab29862a8c904c261bb9d5a02a342285c4dbabf79cee5c4f8818076fd44fb86` 和 `f4a136b63419c0f34dfbfcf76f501ac80a745ad535f5cc9bda2666189a35e9f3`。分词版本、v3 截断、有效分母和现代代表性待核。token frequency 须同版同范围词元分母，DF 须以文件为去重单位，Zipf 须来自获准且为正的 token 比例。SUBTLEX-CH 的具体文件训练和再分发授权、wordfreq 中文组成来源、Leipzig 商业范围、Wikipedia 作者例外与分词协议仍在原审查状态。正式三项数值为空。[固定 Ngrams 分析](../round-09/cl007-009-round9-status.md#c固定ngrams全分析统计采用仍未批准) · [上一轮数据决策](../round-34/integration-round34-data-resources.md)

训练研发和冻结开发继续共享全局 `tatoeba-community` 来源家族。训练分母 84,959，锁定开发来源 11,067，原开发冻结 480。资源内的 `evaluation-boundary.json` 分别声明数据用途、所需的独立开发与保留集、人工复核和正式指标状态。独立来源授权、全局家族与近重复隔离、独立保管、真实输入意图、双审仲裁均通过后再使用既有 `tools.data_pipeline.annotation_workflow`。本轮未取得外部资格，未访问独立保留评估正文，正式 Top-1、Top-5、MRR 均为 `null`。

## 双构建验证

Windows Python 3.12.10 两次独立进程退出 0，分别 25.813 秒和 23.813 秒，错误输出均为空。实际执行命令、工作树 HEAD、当时源码 SHA 和原始输出见 `.local/round21-runs/round36-reading-{build-a,build-b,compare,tests}/`。构建与最终提交不同，源码可按命令回执逐文件 SHA 与实现提交核对。五项专项测试覆盖直接关系、多音去重、复核分离、独立小图穷举容量和键长边界。下列四个文件在两个独立输出目录逐字节相同，比较回执为 `.local/round36-reading-evidence/comparison.json`。

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `reading-evidence.jsonl` | 5,047,982 | `c562db85dd4c623e8d0a9c669bf11ed6a1193c4f55ab3106ddbbad1030f51dce` |
| `review-queue.jsonl` | 174,255 | `a2ec38ad822fbf81e42323d6b1de811db183f5e2cc0eeb27ff2907230027a68a` |
| `evaluation-boundary.json` | 1,350 | `764b471549387bd06798a700384b111a80b9aaaac1944a8ef415d758bf9bf359` |
| `manifest.json` | 9,430 | `e501b0501a8e1c8bfc662c5e003a76ddefd14f2d303a1c7c2e8421611a8d4ea1` |

源码 SHA-256 分别为 `scripts/round36_reading_evidence.py` 的 `c71051a7859cbd9f8771fadce9c5721e34a139b98460c347919b9084f0170c30`、构建入口的 `8dd2e607fa302d1751dafeb42f69f86552bc6e49be032605d892290a33293080` 和专项测试的 `4830e05539fe9dcd8ce6583f0cc174a8b97c0002c3c6af36dee7e52751315ff9`。

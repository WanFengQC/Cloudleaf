# Round 37 读音复核与语言资源

实现提交：ab5f0fa715ca8e085f5a96a7f93dde30a0ca0edc。读音证据保持 Round 36 的原始输入和来源锁。原 480 条的按键、词形和分母使用原冻结版本。

## 待复核任务

本机审核包位于 .local/round37-reading-review。原 229 条保留原文、来源 ID／版本／许可、逐段词条来源、多音与分词事实。201 条有多种读音，228 条可派生 64 键以内的研究输入。两次生成的 6 份文件字节一致。表单中的人员、授权和决定为空。本轮没有收到真实人员的决议，初次 audit 返回 2，pending 229 条。

### 交接给审核人员

1. 在同一目录保留 packet.json 和 manifest.json。将 review-a.json 和 review-b.json 分别复制给两名独立审核员。只在现有使用和分发权限允许的环境交接，不向第三方上传整包。保留授权原件，通过 SHA-256 填写 authorization_sha256，并使用真实人员登记标识填写 person_id。
2. 在 packet.json 内按任务 ID 阅读 evidence。逐条看原文、hypotheses、每段 claims、source_set_disagreements。选择已列明的读音，或驳回现有选择并记录理由。hypothesis_index 是从 0 开始的序号。若怀疑候选截断，保留驳回及更正理由，由资源维护者另做新版本。
3. 每个已填写的 decisions 项包含 action（select 或 reject）、hypothesis_index（驳回时为 null）、reason、reviewed_at（带时区 ISO 8601，例如 2026-12-02T15:00:00+08:00）、evidence_sha256（从本表 task_sha256 复制相同任务的值）。待审项为 null。审核员在提交前各自保管自己的决定。
4. 审计列出 pending、needs-arbitration、selected、rejected。两份答案不一致的已双审任务交独立仲裁员。仲裁表使用相同字段和独立标识，说明采纳原因。复核人员和仲裁员分别保留授权原件供项目负责人核验。

| 操作 | 仓库根目录命令 |
| --- | --- |
| 从已校验 Round 36 证据再生成 | python -X utf8 scripts/manage_round37_readings.py prepare .local/round36-reading-evidence/build-a .local/reading-review-v1 |
| 校验进度和决定 | python -X utf8 scripts/manage_round37_readings.py audit .local/round37-reading-review/packet.json .local/round37-reading-review/review-a.json .local/round37-reading-review/review-b.json .local/round37-reading-review/arbitration.json |
| 完成后冻结 | 同上，将 audit 改为 freeze，最后追加 .local/reading-review-frozen-v1.json |

退出码 0 代表所有表单结构及决定已经完成，2 代表仍有待审或待仲裁，1 代表来源绑定、表单格式、人员独立性或读取失败。冻结采用新路径，记录当前表单的字节身份和每条决定。工具校验表单声明，实际人员及授权由负责人独立核验。即使结构冻结成功，这批词典派生结果仍是本地研究材料。

## 真实统计链路

沿用固定 Tatoeba 中文 2026-10-31 导出及现有 CC BY 2.0 FR 本地研发记录。每个原件仍按 Round 23 锁校验，现有项目审查覆盖本地研究训练。官方条款说明文本默认许可和署名要求，同时保留逐条许可。作者归属核对、派生模型分发和产品许可仍待核实，文件不加入发行包。时间覆盖是该周导出中原有条目的冻结集合，不能由快照日期推断所有观察都来自当代文本。 [Tatoeba 条款](https://tatoeba.org/en/terms_of_use) · [CC BY 2.0 FR](https://creativecommons.org/licenses/by/2.0/fr/)

最少未知标量、最少词元、左侧长词优先分词。丢弃 10 个与冻结非训练区完全重复的片段、4 个规范相同或 trigram Jaccard ≥ 0.8 的开发近重复及 1,768 个训练重复。规范去重与来源内家族隔离用于这次研究对照。训练与诊断仍共享全局 tatoeba-community 来源，无法提供正式独立性。现有正式准入重跑退出 2，预登记、来源与授权、人工 Gold、全局分区、独立封存和参数冻结均缺材料。

| 研究指标 | 实测 |
| --- | ---: |
| 原训练片段／保留 | 86,737／84,955 |
| 保留来源句 ID／片段家族 | 69,685／65,614 |
| 训练词元分母（含未知标记） | 541,697 |
| 有观测的实际词面 | 20,028 |
| 开发片段／含句尾的预测位置 | 11,067／80,318 |
| 同一分词与开发输入的 unigram／bigram 困惑度 | 232.183／151.875 |

Token frequency 用词面实际 token 数除以完整分词 token 分母。Document frequency 按保留的唯一来源句 ID 合并其片段，计算含词 ID 数／总 ID 数。Zipf 是 log10(token count／全部 token 数 × 10^9)，只对真实观测词面生成。缺失保持 unknown，未知标记不输出为词面。两种条件概率采用固定加一和四个 unigram 伪观测的回退，参数未用这个诊断集调优。困惑度衡量同源诊断中的词元预测，正式中文输入 Top-1、Top-5、MRR 继续为 null。

已核查的 CC-CEDICT 和 Unihan 使用范围来自既有固定源锁。Google Books 分区、SUBTLEX-CH、wordfreq、Leipzig、Wikipedia 未扩大产品用途。接下来需要实际可核验的独立中文来源和原创输入意图。Wikinews 现有锁仅覆盖其固定研究开发范围，未获得产品评测许可。正式评估由独立保管者在冻结前登记 train/dev/heldout 来源家族与近重复索引，落实作者授权、双审仲裁、封存和参数预登记。详情见 [研究来源锁](../../../config/language/round23-research-corpora.json) 和 [正式准入契约](../../../config/evaluation/language-readiness-v1.json)。

## 228 条派生读音的真实引擎回放

单立研究夹具 SHA-256 c096eaa0e928d00a51ede65500e0697ba4b7394917270cda5f41cb367ca87c65，每轮 7,833 键，原文逐字校验，保留 200 条有多种读音的可运行记录。另外 1 条仍超 64 键，本次独立分母不含该条。固定原 480 条未改变。两种显式策略分别按基础→补充、补充→基础顺序测试。补充层是已有的 3,810 条、3,643 个字形的固定研究资源。模型实际计数逐字节一致，仅绑定到对应词典 SHA。

| 策略 | 基础原字形 Applied／Top-10 | 补充原字形 Applied／Top-10 | 变化帧 |
| --- | ---: | ---: | ---: |
| stable | 0／0 | 0／0 | 0 |
| 统一排序 | 0／0 | 75／73 | 183 |

各组都有可显示帧。统一排序新增 75 个原字形实际 Applied，无目标退出，同时增加 929 个非目标正文和移出 1,404 个正文。此处按逐帧差分计，不能据此判定非目标都错误。基础和补充的词典 TSV 分别 23,602,173 及 24,223,777 字节，运行时词典估算分别 105,179,680 及 106,701,746 字节。资源校验和绑定测得约 0.95 至 1.35 秒，不含文件读取和进程启动。每轮同步逻辑展开从 79,264,365 增至 100,670,877。统一排序的深度 P95 跨两轮基础 35.958–41.751 ms、补充 35.119–36.543 ms。stable 的按键 P95 由 1.871–2.064 ms 到 2.764–3.659 ms。

命中依赖机器派生读音和本地补充层。正式独立语言分数仍为 null。来源、每案读音、双方逐候选输出和回执位于 .local/round37-readings-runtime，补充数据仍保持独立研究。

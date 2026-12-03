# Cloudleaf 产品能力追踪

Round 39 延续原始 50 项要求、顺序和验收定义。真实桌面为 `not-run/user-paused`。原始需求与退出条件见 [产品范围](../product-scope.md)，本轮依赖、缺口和实施顺序见 [F0／F1／F2／B 追踪](round-39/foundation.md)。

| 原需求 | 当前状态 | 证据与缺口 |
| --- | --- | --- |
| REQ-IN-01 | automated-verified | 核心提交、原文回退，以及无窗口隔离 Windows 与模拟 TSF 的显式原文事务 |
| REQ-IN-02 | automated-verified | 光标、退格和 UTF-16 边界有契约测试，应用输入兼容待核 |
| REQ-IN-03 | automated-verified | 独立原文动作、Enter 高亮、空格、数字与原事务隔离。真实应用键位待核 |
| REQ-IN-04 | manual-not-run | 隔离宿主可切换模式，真实系统修饰键矩阵未执行 |
| REQ-IN-05 | implemented | 默认关闭。小数、型号、前后零和复杂字面回归保留，原文在自绘窗口可明确提交。实际混排质量待验 |
| REQ-PY-01 | automated-verified | 标准全拼、分隔符及音节解析回归 |
| REQ-PY-02 | automated-verified | 多切分候选格和固定 Scheme 差分 |
| REQ-PY-03 | research-only | Round 37 将长句误键的目标由第 18 升为第 10 并实际 Applied。Round 38 保留原 ASCII [15,17) 单次换位合同，正确拼音和误键的独立搜索及帧证据已保留。通用召回与正式质量仍需验证。 |
| REQ-PY-04 | research-only | 只使用明确配置方向，固定实验帧中可选择尾部救援候选。产品默认配置未启用 |
| REQ-PY-05 | automated-verified | 固定 16,384 边内两条目标仍排第 1，事件 79 空格 Applied，既有 43 个恢复图及 349 个未触顶对照保持一致 |
| REQ-PY-06 | automated-verified | 小鹤双拼配置、输入轨迹与关闭语义已测 |
| REQ-CA-01 | automated-verified | 可追溯词条格、来源和多条合法路径 |
| REQ-CA-02 | implemented | PositionDag 保有完整图与确定性预算。新增按图工作量选择成组排除及紧凑路径／同文索引的独立对照。正式空闲尾延迟与真实系统性能尚未放行。 |
| REQ-CA-03 | research-only | 统一排序主研究加入版本化词级模型、条件首选和选择性精确证据。准入前保留原 lexical，独立语言质量待验。 |
| REQ-CA-04 | automated-verified | 候选去重、预算诊断和修订过滤 |
| REQ-CA-05 | research-only | R37 转移缓存与稳定前缀提案复用继续保持会话和资源绑定。R38 对照首个容量上限前的提案准入和全局重算，沿用原起点键。默认使用原路径。 |
| REQ-CA-06 | research-only | 独立释义按任务和输入修订隔离；宿主活动词典变动使旧释义失效 |
| REQ-LE-01 | automated-verified | 仅可信 Applied 可产生学习凭据。显式实验候选、原文、译文与 Unknown 不学习 |
| REQ-LE-02 | automated-verified | 关闭与清理学习的存储回归，敏感场景人工验证待做 |
| REQ-LE-03 | automated-verified | 用户词库编辑、持久化、备份与恢复自动回归。设置中心新增查询、分页和稳定 ID 选择；同库写入与隔离宿主代次更新另有回归 |
| REQ-DI-01 | blocked | Tatoeba 研究词级模型可加载，token、DF、Zipf 分母分离。新独立来源尚缺正文训练和再分发权利。正式现代频率仍为 unknown。 |
| REQ-DI-02 | automated-verified | 229 条来源读音保留既有双审、仲裁及冻结入口，当前 229 条待人工审查。228 条机器派生继续独立研究。 |
| REQ-DI-03 | automated-verified | 基础和补充槽独立加载、切换与回退；双 Windows 无窗口宿主可收敛，进程中断和既有发布回退保留 |
| REQ-DI-04 | research-only | 继续保留研究词头与原始英语义项索引。新来源的词性字段经范围审查，正式 POS、义项关联、定向翻译待内容与授权审读。 |
| REQ-DI-05 | automated-verified | 源身份及准备失败不改变活动快照；Unknown 待明确处置后应用，用户词库代次保全 |
| REQ-TR-01 | research-only | Bridge 与独立 Win32 长释义页具有输入修订门禁，可核验研究索引及来源。真实桌面和正式语义数据待验收 |
| REQ-TR-02 | research-only | 固定 Marian 研究比较旧 Beam、新保守终止、默认 Greedy，以及有界完整性再解码。保留原始译文与失败，正式质量等待人工审核。 |
| REQ-TR-03 | manual-not-run | 原生面板及隔离宿主确认代码保留。独立释义页新增受修订限制的复制。正式 TSF 翻译交互与真实桌面待验 |
| REQ-TR-04 | automated-verified | 默认自动档及原线程配置保留。独立协作档可在安全解码边界有界让出，测量真实推理重叠、等待、取消和进程退出。正式资源门槛仍待验。 |
| REQ-TR-05 | blocked | 固定 Marian 仅研究。锁定 M2M-100 418M 原件版本与下载体积，权重下载授权及分发资格待确认。 |
| REQ-TR-06 | implemented | 独立面板支持自定义在线 API 和显式回环服务，真实本机套接字测试覆盖选择、同意、协议与重启默认禁用 |
| REQ-TR-07 | automated-verified | 显式授权、凭据隔离和禁默认联网，独立人工安全验证未执行 |
| REQ-WIN-01 | blocked | 已有原生 TSF 代码，隔离环境和注册批准缺失 |
| REQ-WIN-02 | manual-not-run | 隔离宿主、云笺自绘及应用接管的 TSF 候选均有原文动作。代绘列表复用既有确认事务，并拒绝旧控件回调。真实应用暂停 |
| REQ-WIN-03 | manual-not-run | 候选布局跟随光标、使用目标监视器工作区及 DPI；TSF 合同由模块回归检验。云笺自绘可访问性与真实交互待验 |
| REQ-WIN-04 | automated-verified | 三态、未知隔离、迟到回执与恢复路径自动回归 |
| REQ-WIN-05 | manual-not-run | 记事本、浏览器、办公编辑和多行真实应用未执行 |
| REQ-CFG-01 | implemented | 隔离 Windows 输入宿主可对同一配置文件热应用并回执，组合和未知提交延迟处理。设置文件拒绝重复字段；正式 TSF 及桌面验收待办 |
| REQ-CFG-02 | implemented | 资源页按宿主展示期望及活动修订、基础和补充层、模型、用户代次和失败；可分别切换及回退。活动代次依照实际回执显示，跨路径代次相同不能证明同库 |
| REQ-QA-01 | automated-verified | 本地全回归和最终 Windows/Linux push CI 单独核验 |
| REQ-QA-02 | blocked | 继续保留冻结 480 条和原 57 条失召回，实际候选回放与人工正式评估独立。正式 Top-1、Top-5、MRR 为 null。 |
| REQ-QA-03 | research-only | 分开验证搜索无插桩延迟、真实分配和 Worker 并发。正式空闲与并发性能门槛仍待验，真实 Windows 应用未执行。 |
| REQ-QA-04 | blocked | 状态机和有界资源回归保留，8h/24h 准入未放行 |
| REQ-QA-05 | implemented | 隔离发行包含版本化词典登记清单和只读预检；研究补充不入默认包。签名 unsigned、系统安装待验收 |
| REQ-QA-06 | automated-verified | 不输出私人输入的研发协议、本地默认与学习保护，经自动检查 |
| REQ-QA-07 | automated-verified | 来源锁、许可原件、依赖和产物校验可重放 |
| REQ-PL-01 | automated-verified | 共享 Rust 核心在 Windows/Linux 构建；新增严格的双向 UTF-8／UTF-16 偏移转换，拒绝分裂代理对 |
| REQ-PL-02 | not-implemented | macOS InputMethodKit 仍在正式产品范围，原生适配尚未实现。 |
| REQ-PL-03 | not-implemented | Linux Fcitx5／IBus 仍在正式产品范围，原生适配尚未实现。 |
| REQ-PL-04 | implemented | 锁定版本、兼容资源与精确提交证据已具备，产品发行流程待验 |

桌面暂停，TSF 与长测未执行。独立人工 gold、正式词频、语义内容和模型分发许可仍各自受限，CL-010 保持关闭。

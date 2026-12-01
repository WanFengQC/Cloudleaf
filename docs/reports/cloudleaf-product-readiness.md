# Cloudleaf 产品能力追踪

Round 34 延续原始 50 项要求和验收定义。真实桌面为 `not-run/user-paused`。原始需求与交付条件见[产品范围](../product-scope.md)，本轮证据见[交付状态](integration-round34-status.md)。

| 原需求 | 当前状态 | 证据与缺口 |
| --- | --- | --- |
| REQ-IN-01 | automated-verified | 核心提交、原文回退，以及无窗口隔离 Windows 与模拟 TSF 的显式原文事务 |
| REQ-IN-02 | automated-verified | 光标、退格和 UTF-16 边界有契约测试，应用输入兼容待核 |
| REQ-IN-03 | automated-verified | 独立原文动作、Enter 高亮、空格、数字与原事务隔离。真实应用键位待核 |
| REQ-IN-04 | manual-not-run | 隔离宿主可切换模式，真实系统修饰键矩阵未执行 |
| REQ-IN-05 | implemented | 默认关闭。小数、型号、前后零和复杂字面回归保留，原文在自绘窗口可明确提交。实际混排质量待验 |
| REQ-PY-01 | automated-verified | 标准全拼、分隔符及音节解析回归 |
| REQ-PY-02 | automated-verified | 多切分候选格和固定 Scheme 差分 |
| REQ-PY-03 | research-only | 一次邻位交换可进入显式实验帧并提交。多词条路径共享一次编辑额度，长句目标召回待验证 |
| REQ-PY-04 | research-only | 只使用明确配置方向，固定实验帧中可选择尾部救援候选。产品默认配置未启用 |
| REQ-PY-05 | automated-verified | 固定 16,384 边内两条目标仍排第 1，事件 79 空格 Applied，既有 43 个恢复图及 349 个未触顶对照保持一致 |
| REQ-PY-06 | automated-verified | 小鹤双拼配置、输入轨迹与关闭语义已测 |
| REQ-CA-01 | automated-verified | 可追溯词条格、来源和多条合法路径 |
| REQ-CA-02 | implemented | PositionDag 满桶时只跳过严格劣于末位的完整评分，逻辑预算不变。简拼绝对延迟仍 partial |
| REQ-CA-03 | research-only | 同一 InputEngine 显式融合 lexical 与字符候选，固定 Windows 无窗口宿主验证候选提交与回退。正式语言指标为 null |
| REQ-CA-04 | automated-verified | 候选去重、预算诊断和修订过滤 |
| REQ-CA-05 | research-only | 独立解释弧增量复用了追加与末尾退格，复杂边界完整重算，生产仍关闭跨键增量 |
| REQ-CA-06 | research-only | 独立释义按任务和输入修订隔离；宿主活动词典变动使旧释义失效 |
| REQ-LE-01 | automated-verified | 仅可信 Applied 可产生学习凭据。显式实验候选、原文、译文与 Unknown 不学习 |
| REQ-LE-02 | automated-verified | 关闭与清理学习的存储回归，敏感场景人工验证待做 |
| REQ-LE-03 | automated-verified | 用户词库编辑、持久化、备份与恢复自动回归 |
| REQ-DI-01 | blocked | 固定词库可追溯，正式现代统计词频与独立质量未获批 |
| REQ-DI-02 | automated-verified | 原子管线、双构建、来源核对与坏数据拒绝 |
| REQ-DI-03 | automated-verified | 基础和补充槽独立加载、切换与回退；双 Windows 无窗口宿主可收敛，进程中断和既有发布回退保留 |
| REQ-DI-04 | research-only | 语义索引可按中文词头和完整英语义项查询，保留来源和缺失词性；正式词性和显式义项关系仍缺 |
| REQ-DI-05 | automated-verified | 源身份及准备失败不改变活动快照；Unknown 待明确处置后应用，用户词库代次保全 |
| REQ-TR-01 | research-only | Bridge 与独立 Win32 长释义页具有输入修订门禁，可核验研究索引及来源。真实桌面和正式语义数据待验收 |
| REQ-TR-02 | research-only | 63 条固定双向模型原文一致，增译指令有明确人工复核提示，角色和隐含排他仍缺独立评估 |
| REQ-TR-03 | manual-not-run | 原生面板及隔离宿主确认代码保留，真实交互继续暂停 |
| REQ-TR-04 | automated-verified | 隔离宿主、独立面板和 Bridge 使用同一后台 Worker 协议，定额计算池、取消、方向切换和结果身份均有无窗口回归 |
| REQ-TR-05 | blocked | 已核对替代权重及部署方案，新增权重授权、实测和独立分发审批待交付 |
| REQ-TR-06 | implemented | 独立面板支持用户自定义在线 API 与本地协议回归 |
| REQ-TR-07 | automated-verified | 显式授权、凭据隔离和禁默认联网，独立人工安全验证未执行 |
| REQ-WIN-01 | blocked | 已有原生 TSF 代码，隔离环境和注册批准缺失 |
| REQ-WIN-02 | manual-not-run | 隔离宿主和云笺自绘有显式原文动作，应用自绘 TSF 候选的原文入口待解决。真实应用暂停 |
| REQ-WIN-03 | manual-not-run | 隔离宿主候选可构建，DPI、可访问性和实际候选交互未验 |
| REQ-WIN-04 | automated-verified | 三态、未知隔离、迟到回执与恢复路径自动回归 |
| REQ-WIN-05 | manual-not-run | 记事本、浏览器、办公编辑和多行真实应用未执行 |
| REQ-CFG-01 | implemented | 隔离 Windows 输入宿主可对同一配置文件热应用并回执，组合和未知提交延迟处理。正式 TSF 及桌面验收待办 |
| REQ-CFG-02 | implemented | 资源页按宿主展示期望及活动修订、基础和补充层、模型、用户代次和失败；可分别切换及回退 |
| REQ-QA-01 | automated-verified | 本地全回归和最终 Windows/Linux push CI 单独核验 |
| REQ-QA-02 | blocked | 480 条固定开发抽样保留完整分母，248 条实际候选池对照。独立人工 gold 和来源家族隔离缺失 |
| REQ-QA-03 | research-only | Round 34 默认简拼三组均超绝对延迟门槛。243 键全拼研究上下文与 Worker 重叠窗口 P95 48.835 ms，仍处实验阶段 |
| REQ-QA-04 | blocked | 状态机和有界资源回归保留，8h/24h 准入未放行 |
| REQ-QA-05 | implemented | 隔离发行包含版本化词典登记清单，研究补充不入默认包；签名 unsigned、系统安装待验收 |
| REQ-QA-06 | automated-verified | 不输出私人输入的研发协议、本地默认与学习保护，经自动检查 |
| REQ-QA-07 | automated-verified | 来源锁、许可原件、依赖和产物校验可重放 |
| REQ-PL-01 | automated-verified | 共享 Rust 核心在 Windows/Linux 构建，平台业务隔离 |
| REQ-PL-02 | not-implemented | macOS InputMethodKit 系统适配待实现 |
| REQ-PL-03 | not-implemented | Linux Fcitx5 / IBus 系统适配待实现 |
| REQ-PL-04 | implemented | 锁定版本、兼容资源与精确提交证据已具备，产品发行流程待验 |

桌面暂停，TSF 与长测未执行。独立人工 gold、正式词频、语义内容和模型分发许可仍各自受限，CL-010 保持关闭。

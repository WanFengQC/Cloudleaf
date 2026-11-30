# Cloudleaf 产品能力追踪

Round 32 延续原始 50 项要求和验收定义。真实桌面为 `not-run/user-paused`。原始需求与交付条件见[产品范围](../product-scope.md)，本轮证据见[交付状态](integration-round32-status.md)。

| 原需求 | 当前状态 | 证据与缺口 |
| --- | --- | --- |
| REQ-IN-01 | automated-verified | 全拼、组成、编辑、明确提交与原文回退已有固定事件回归 |
| REQ-IN-02 | automated-verified | 光标、退格和 UTF-16 边界有契约测试，应用输入兼容待核 |
| REQ-IN-03 | automated-verified | 空格、数字、分页与事务测试通过，真实键位覆盖待核 |
| REQ-IN-04 | manual-not-run | 隔离宿主可切换模式，真实系统修饰键矩阵未执行 |
| REQ-IN-05 | implemented | 默认关闭。数字小数点、前导／尾随零及标记型号连字符可与有词典支撑的中文组合。明确原文提交与高亮选择各有回执。真实应用待验收 |
| REQ-PY-01 | automated-verified | 标准全拼、分隔符及音节解析回归 |
| REQ-PY-02 | automated-verified | 多切分候选格和固定 Scheme 差分 |
| REQ-PY-03 | research-only | 相邻转置、正常输入、开关关闭有同轮对照。paio 的完整原解释会阻止转置，即使规则开启也缺少票候选，独立误改率缺测 |
| REQ-PY-04 | research-only | n/l 规则和编辑代价按配置复验，精确解释优先。关闭保持原行为，独立误配率缺测 |
| REQ-PY-05 | automated-verified | 固定 16,384 边内两条目标仍排第 1，事件 79 空格 Applied，既有 43 个恢复图及 349 个未触顶对照保持一致 |
| REQ-PY-06 | automated-verified | 小鹤双拼配置、输入轨迹与关闭语义已测 |
| REQ-CA-01 | automated-verified | 可追溯词条格、来源和多条合法路径 |
| REQ-CA-02 | implemented | PositionDag 满桶时只跳过严格劣于末位的完整评分，逻辑预算不变。简拼绝对延迟仍 partial |
| REQ-CA-03 | research-only | 27 条精确重放与六种排序／候选组合保留。字符上下文能找回部分整句，词语重排与补充层仍有退化，默认 lexical 保留 |
| REQ-CA-04 | automated-verified | 候选去重、预算诊断和修订过滤 |
| REQ-CA-05 | research-only | 独立解释弧增量复用了追加与末尾退格，复杂边界完整重算，生产仍关闭跨键增量 |
| REQ-CA-06 | research-only | 独立释义按任务和输入修订隔离；宿主活动词典变动使旧释义失效 |
| REQ-LE-01 | automated-verified | 仅可信 Applied 产生学习凭据，译文与 Unknown 不学习 |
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
| REQ-WIN-02 | manual-not-run | 原生事件映射、焦点及事务隐式测试保留，实际跨应用暂停 |
| REQ-WIN-03 | manual-not-run | 隔离宿主候选可构建，DPI、可访问性和实际候选交互未验 |
| REQ-WIN-04 | automated-verified | 三态、未知隔离、迟到回执与恢复路径自动回归 |
| REQ-WIN-05 | manual-not-run | 记事本、浏览器、办公编辑和多行真实应用未执行 |
| REQ-CFG-01 | implemented | 隔离 Windows 输入宿主可对同一配置文件热应用并回执，组合和未知提交延迟处理。正式 TSF 及桌面验收待办 |
| REQ-CFG-02 | implemented | 资源页按宿主展示期望及活动修订、基础和补充层、模型、用户代次和失败；可分别切换及回退 |
| REQ-QA-01 | automated-verified | 本地全回归和最终 Windows/Linux push CI 单独核验 |
| REQ-QA-02 | blocked | 先用精确 Round 31 工件复验原工作表，再单独记录读音勘误与候选池实验。无独立人工 gold，语言指标为 null |
| REQ-QA-03 | research-only | 171 键全拼 1.636×、4/12 单轮达倍率门槛，243 键全拼 1.790×、6/12 单轮达倍率门槛。简拼绝对延迟与真实 Windows 性能仍待验收 |
| REQ-QA-04 | blocked | 状态机和有界资源回归保留，8h/24h 准入未放行 |
| REQ-QA-05 | implemented | 隔离发行包含版本化词典登记清单，研究补充不入默认包；签名 unsigned、系统安装待验收 |
| REQ-QA-06 | automated-verified | 不输出私人输入的研发协议、本地默认与学习保护，经自动检查 |
| REQ-QA-07 | automated-verified | 来源锁、许可原件、依赖和产物校验可重放 |
| REQ-PL-01 | automated-verified | 共享 Rust 核心在 Windows/Linux 构建，平台业务隔离 |
| REQ-PL-02 | not-implemented | macOS InputMethodKit 系统适配待实现 |
| REQ-PL-03 | not-implemented | Linux Fcitx5 / IBus 系统适配待实现 |
| REQ-PL-04 | implemented | 锁定版本、兼容资源与精确提交证据已具备，产品发行流程待验 |

桌面暂停，TSF 与长测未执行。独立人工 gold、正式词频、语义内容和模型分发许可仍各自受限，CL-010 保持关闭。

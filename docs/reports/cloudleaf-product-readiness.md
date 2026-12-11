# Cloudleaf 产品能力追踪

Round 41 增加[三平台能力覆盖](round-41/feature-closure.md)，逐项记录实际生产接入、验证和等待事项。

Round 42 的 Unix 设置、凭据、原生授权、剪贴板和独立工件实施范围与验收状态见 [本轮产品能力增量](round-42/status.md)。

Round 43A 补齐真实桌面验收前的原生兼容性与资源生命周期前置修复（Windows TSF `ITfDisplayAttributeProvider` 与注册回滚、Linux/macOS 跨会话生产词库快照共享与多会话回执聚合、GNOME 无 Data Control 时的 GTK4 预览复制回退与 Fcitx5 模式持久化、macOS 选区覆写与零宽/多屏候选定位、统一桥接超时与 `cloudleaf-native-core` 依赖边界审计），详见 [Round 43A 设计](round-43/design.md) 与 [Round 43A 目录](round-43/README.md)。全部 50 项稳定需求状态不因前置修复提前升格为真实桌面验收通过。

Round 40 延续原始 50 项要求、顺序和验收定义。真实桌面为 `not-run/user-paused`。原始需求见 [产品范围](../product-scope.md)，实际增量见 [本轮功能闭环](round-40/feature-closure.md)。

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
| REQ-LE-03 | automated-verified | 生产 TSF Host 通过同库增词、禁用、组合保留和空闲后生效回放。真实应用待验 |
| REQ-DI-01 | blocked | Tatoeba 研究词级模型可加载，token、DF、Zipf 分母分离。新独立来源尚缺正文训练和再分发权利。正式现代频率仍为 unknown。 |
| REQ-DI-02 | automated-verified | 229 条来源读音保留既有双审、仲裁及冻结入口，当前 229 条待人工审查。228 条机器派生继续独立研究。 |
| REQ-DI-03 | automated-verified | 基础和补充槽独立加载、切换与回退；双 Windows 无窗口宿主可收敛，进程中断和既有发布回退保留 |
| REQ-DI-04 | research-only | 继续保留研究词头与原始英语义项索引。新来源的词性字段经范围审查，正式 POS、义项关联、定向翻译待内容与授权审读。 |
| REQ-DI-05 | automated-verified | 源身份及准备失败不改变活动快照；Unknown 待明确处置后应用，用户词库代次保全 |
| REQ-TR-01 | research-only | Bridge 与独立 Win32 长释义页具有输入修订门禁，可核验研究索引及来源。真实桌面和正式语义数据待验收 |
| REQ-TR-02 | research-only | 生产 TSF 复用真实离线 Worker，固定 Marian 双向结果提交到受控 COM 文档。正式质量和分发待审 |
| REQ-TR-03 | manual-not-run | 生产 TSF 菜单、无激活预览、显式确认、当前文档写会话已接入。真实桌面暂停 |
| REQ-TR-04 | automated-verified | 默认自动档及原线程配置保留。独立协作档可在安全解码边界有界让出，测量真实推理重叠、等待、取消和进程退出。正式资源门槛仍待验。 |
| REQ-TR-05 | blocked | 固定 Marian 仅研究。锁定 M2M-100 418M 原件版本与下载体积，权重下载授权及分发资格待确认。 |
| REQ-TR-06 | implemented | 生产 TSF 独立 Broker 复用用户自定义线上和本机服务，本机请求及逐次同意已验证 |
| REQ-TR-07 | automated-verified | 显式授权、凭据隔离和禁默认联网，独立人工安全验证未执行 |
| REQ-WIN-01 | blocked | 已有原生 TSF 服务、`ITfDisplayAttributeProvider` 与注册事务逆序回滚验证，显示名称统一为「云笺 Cloudleaf」；`IMMERSIVESUPPORT`/`SYSTRAYSUPPORT` 暂未声明，隔离真机环境与注册批准仍缺失 |
| REQ-WIN-02 | manual-not-run | 原文入口保留，生产 TSF 增加候选和文档选区翻译。真实应用待验 |
| REQ-WIN-03 | manual-not-run | 自绘候选通过隐藏 Win32/MSAA、分页、原文和研究长释义回归。真实读屏、DPI 和跨屏待验 |
| REQ-WIN-04 | automated-verified | 三态、未知隔离、迟到回执与恢复路径自动回归 |
| REQ-WIN-05 | manual-not-run | 记事本、浏览器、办公编辑和多行真实应用未执行 |
| REQ-CFG-01 | implemented | 生产 Host 观察同一用户目录，回执、拼音方案与空闲应用已验证。标点及注释热偏好待办 |
| REQ-CFG-02 | implemented | 生产 TSF 资源回执绑定实际身份与目录，失活后过期。大型不同快照热换受并存预算约束 |
| REQ-QA-01 | automated-verified | 本地全回归和最终 Windows/Linux push CI 单独核验 |
| REQ-QA-02 | blocked | 继续保留冻结 480 条和原 57 条失召回，实际候选回放与人工正式评估独立。正式 Top-1、Top-5、MRR 为 null。 |
| REQ-QA-03 | research-only | 分开验证搜索无插桩延迟、真实分配和 Worker 并发。正式空闲与并发性能门槛仍待验，真实 Windows 应用未执行。 |
| REQ-QA-04 | blocked | 状态机和有界资源回归保留，8h/24h 准入未放行 |
| REQ-QA-05 | implemented | 隔离发行包含版本化词典登记清单和只读预检；研究补充不入默认包。签名 unsigned、系统安装待验收 |
| REQ-QA-06 | automated-verified | 不输出私人输入的研发协议、本地默认与学习保护，经自动检查 |
| REQ-QA-07 | automated-verified | 来源锁、许可原件、依赖和产物校验可重放 |
| REQ-PL-01 | automated-verified | 共享 Rust 核心在 Windows/Linux 构建；新增严格的双向 UTF-8／UTF-16 偏移转换，拒绝分裂代理对 |
| REQ-PL-02 | implemented | 原生 IMKInputController 和 Rust ABI 2 会话已接入，Round 43A 修复选区覆写、零宽/多屏候选定位并补齐 15 项选区完整性与跨会话快照回放；真实应用验收待执行 |
| REQ-PL-03 | implemented | 原生 Fcitx5 addon 连共享 Rust ABI 2 会话，Round 43A 补齐跨会话生产快照共享、按上下文模式保持与无 Data Control 时的 GTK4 预览回退；真实桌面验收与 IBus 待办 |
| REQ-PL-04 | implemented | 锁定版本、兼容资源与精确提交证据已具备，产品发行流程待验 |

桌面暂停，TSF 与长测未执行。独立人工 gold、正式词频、语义内容和模型分发许可仍各自受限，CL-010 保持关闭。

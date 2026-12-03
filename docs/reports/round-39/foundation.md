# Round 39 基础架构与 50 项依赖

[原产品范围](../../product-scope.md) 继续规定每项退出条件。下表按既有顺序绑定实现入口、生产使用者和阻塞。F0 为跨模块或正确性基础，F1 为产品功能，F2 为可独立替换的后期优化，B 为必须从外部取得的证据。高修改成本主要来自持久格式或多宿主事务，低成本主要来自已具备有效替换接口的实现。

| REQ | 入口、直接使用者 | 优先项、可替换性和验收缺口 |
| --- | --- | --- |
| REQ-IN-01 | cloudleaf-input 提交和原文 → Bridge／TSF／隔离输入 | F0。三态及原文合同影响所有宿主。验证回执、旧帧和恢复 |
| REQ-IN-02 | types 偏移、核心 preedit → 平台组合 | F0。字节与 UTF-16 相互转换保持原意。真实非 ASCII 光标/选区验收仍需平台 |
| REQ-IN-03 | input 选择 → TSF 候选 UI | F1。显式原文、数字、Enter／Space 和翻页共用事务，应用代绘原文动作本轮推进 |
| REQ-IN-04 | Windows 键转换与 core 模式 → 系统键机 | F1/B。按键是否接管由核心判断，Shift/Caps/快捷键真实矩阵需外部环境 |
| REQ-IN-05 | input mixed → 适配器原文提交 | F1/F2。可替换策略，保护数字字面；默认关闭，质量与真实应用独立验收 |
| REQ-PY-01 | pinyin parser → input/search | F2。音节算法在服务接口之后，保全全拼配置和输入映射 |
| REQ-PY-02 | pinyin scheme → lattice builder | F2。可替换多切分搜索，显式保留预算和证据 |
| REQ-PY-03 | pinyin correction → search rescue | F2/B。纠错算法可换，已有编辑区间回放保留，正式精确率待独立数据 |
| REQ-PY-04 | pinyin fuzzy → 研究候选 | F2/B。方向配置保持，默认关闭，待正确输入误改和正式质量 |
| REQ-PY-05 | search admission → input frame | F2。试验限额可替换，保留超限回退和长句事务 |
| REQ-PY-06 | cloudleaf-settings scheme → input | F1。已有小鹤方案，核对界面实配及新的原生宿主接入 |
| REQ-CA-01 | dictionary → lattice → InputEngine | F0。稳定条目 ID 与词格内部索引分开，数据快照可更换 |
| REQ-CA-02 | search position/runtime → input | F2。默认 PositionDag 保留，端到端简拼尾延迟待后期对照 |
| REQ-CA-03 | search ranking → realtime 深度请求 | F2/B。词级模型和排序可替换，正式质量及审批待办 |
| REQ-CA-04 | 候选 frame 与诊断 → TSF/Bridge | F0。帧修订、预算、唯一 ID 和过期拒绝直接影响提交 |
| REQ-CA-05 | search 前缀缓存 → core 查询 | F2。缓存特性可替换，事件/视图协议保持，默认策略保持 |
| REQ-CA-06 | semantic lookup → 释义／候选呈现 | F1/B。查询和复制走实际输入修订，有效资源及原生候选审批尚待 |
| REQ-LE-01 | input 提交证据 → user 学习 | F0。Applied 才学习，未知、原文和译文不学习 |
| REQ-LE-02 | user store → 设置及宿主资源 | F0/F1。可关闭、清除且拒绝旧写，活动代次需要实际回执 |
| REQ-LE-03 | user store → 设置中心／输入候选 | F0/F1。配置页可查选条目和保存，持久 ID、同库写锁时限与冲突正确性不可后置 |
| REQ-DI-01 | 词典版本与频率 → search | B/F2。待获权的现代统计，未知值保留，模型可独立替换 |
| REQ-DI-02 | 数据源、稳定读音与审核 → 发布 | B。自动来源保护已有机制，229 条真实人工审核未交付 |
| REQ-DI-03 | 词典槽与资源回执 → 原生/隔离宿主 | F0。资源损坏、并发切换、回退及迁移不得破坏用户资料 |
| REQ-DI-04 | 版本化语义索引 → 查询和翻译 | F1/B。可替换提供者，实际 POS、义项、关系及有向内容待权利和人工审读 |
| REQ-DI-05 | 词典和用户身份 → 活动快照 | F0。验证代次、新旧资源与 Unknown 提交的切换顺序 |
| REQ-TR-01 | SemanticDictionary → 独立 Win32 释义 | F1/B。词头、短语、英文精确反查、长义项和来源，正式内容仍待审 |
| REQ-TR-02 | TranslationProvider → 后台服务和产品面板 | F1/F2/B。现成真实 Marian 优先接通产品，解码和质量仍可独立优化 |
| REQ-TR-03 | panel／Bridge／host → 用户确认事务 | F1/B。隔离流程的原文和译文独立，Windows TSF 真实面板接入另验 |
| REQ-TR-04 | TranslationService／IPC → Worker | F0/F2。隔离、限额和退出保留，调度表现属可替换的优化项 |
| REQ-TR-05 | model catalog → Worker loader／发行 | B。模型资产、语言字典、许可及质量分别验收 |
| REQ-TR-06 | online transport → PanelController | F1。显式在线和本机服务走同一协议，配置和能力可独立验证 |
| REQ-TR-07 | consent/SecretStore → Provider | F0。每次发送身份、无默认网络、无重定向、不向日志写密钥 |
| REQ-WIN-01 | Native Service → TSF 生命周期 | F1/B。注册/激活仍等隔离环境与批准 |
| REQ-WIN-02 | Native Layer → app／IME 代绘 | F0/F1/B。候选与原文身份分离、关闭后旧回调无效，真实应用待验 |
| REQ-WIN-03 | Windows candidate/platform UI → 应用用户 | F1/B。候选交互与位置可部署，读屏及实际应用须独立核验 |
| REQ-WIN-04 | edit session/回执 → 核心事务 | F0。Unknown 不自动重试，异步和过期结果隔离 |
| REQ-WIN-05 | TSF → 真实应用矩阵 | B。记事本、浏览器、办公、多行及系统环境待授权 |
| REQ-CFG-01 | InputPreferencesRepository → 设置 UI／宿主 | F0/F1。规范持久内容、应用时机及活动修订，保持旧配置迁移 |
| REQ-CFG-02 | language resources／host receipt → 设置 UI | F1/F0。显示活动与期望，配置损坏拒绝，保持回滚 |
| REQ-QA-01 | workspace 静态、测试、CI → 精确交付 | F0。记录当前 SHA，失败保留，不回填上次 CI |
| REQ-QA-02 | 正式准入和隔离语料 → 语言评估 | B。分别落实明确版权、人工 Gold、冻结、独立分区和保管 |
| REQ-QA-03 | 输入和 Worker → 端到端性能 | F2/B。固定 P95、P99、并发及真实应用阈值照旧 |
| REQ-QA-04 | 隔离宿主状态机 → 长测和恢复 | B/F0。长期运行需真实环境，已有事务正确性必须维持 |
| REQ-QA-05 | release_stage → 安装运维 | F1/B。增加只读预检，临时目录回退、用户保留，真实安装待授权 |
| REQ-QA-06 | core privacy／consent → 所有宿主与提供者 | F0。数据最小化、学习和连接测试界限不可后置 |
| REQ-QA-07 | 锁、许可和证据 → 工件发布 | F0。以实际包和源内容核验许可证、来源和校验 |
| REQ-PL-01 | shared Rust input/types → 各适配器 | F0。共享业务无 Windows 类型，平台接口按文本单位映射 |
| REQ-PL-02 | InputMethodKit → macOS 适配 | F1/B。实际 SDK 和测试环境待落实，禁止用核心构建代替原生 |
| REQ-PL-03 | Fcitx5/IBus → Linux 适配 | F1/B。Fcitx5 优先，平台原生交互需实际 SDK 和宿主证据 |
| REQ-PL-04 | release_stage／CI → 系统发布 | F1/B。版本化声称、组件、清单、回滚和迁移，经签名和实际系统验收才发行 |

## 边界审阅

共享 Rust 引擎是事务和候选身份的所有者。TSF 有具体 Win32／COM 实现并引用资源/输入快照，但候选不得在适配器二次排序。深度任务的取消、会话及资源身份继续由已有入口校验。核心已明确区分原文、规范化与候选路径索引，后续平台只按输入帧、候选 ID 和回执工作。

语义索引的词条、词性与义项有版本化身份。当前展示层仍区分源英文原始义项与获审有向翻译。用户词典持久代次与活动快照分离。替换词格、语言模型和翻译提供者时，产品层应继续只消费稳定的配置／资源和结果身份。

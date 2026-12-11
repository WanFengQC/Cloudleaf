# Linux / macOS 跨会话生产词库快照共享与多会话回执报告

## 1. 根因回顾

Round 42 审计发现：`adapters/native-core/src/product.rs` 中 `Active::new()` 先用内嵌 64 条 `PROTOTYPE_TSV` 初始化引擎，导致 Linux Fcitx5 在焦点切换后重建 `CloudleafSession`、或 macOS 新 IMK 客户端创建会话时，即使共享 `Runtime` 后台早已核验加载 123,544 条 CC-CEDICT + 44,431 条 Unihan 生产词库，新会话仍会暂时回退至 64 条原型词典；同时 `exchange.active` 仅保存单个槽位，多会话并存时存在互相覆盖回执的问题。

## 2. 架构修复（保持 ABI 2 与既有 `ResourceState` 契约）

- **运行时持有最后已核验生产快照**：`Exchange` 保存最新共享 `Update`（内含 `Arc<Resource>`、`ResourceState`、配置修订及 `InputPreferences`）与单调标记 `verified_production: AtomicBool`。
- **新会话零 I/O 立即继承**：`cloudleaf_session_open()` 创建新 `Session` 时，直接从 `Exchange` 读取当前共享 `Update`，通过 `Arc::clone` 继承已核验的 `SearchSnapshot` 与用户词库叠加层，以及当前生效的 `InputPreferences`：
  - 不重新读取词典文件；
  - 不重新构建大型搜索索引；
  - 不等待后台线程或磁盘 I/O，不阻塞原生焦点回调。
- **生产快照防回退保护**：一旦 `verified_production` 置真，不允许非预期覆盖回 64 条内嵌应急词典；配置损坏或指向缺失/非法文件时，保留上一个已核验生产快照并明确报告 `Rejected` / `ReloadRequired`（仅在首次冷启动且尚无任何有效生产快照时使用应急词典并报告 `StartupFallback` / `Preparing`）。
- **多会话回执聚合**：将 `exchange.active` 由单槽升级为 `BTreeMap<u64, ActiveReceipt>`（按会话自增 ID 隔离，会话释放时自动注销）；后台写入磁盘回执时按优先级聚合（存在 `Deferred` 会话优先上报等待状态 > `ReloadRequired`/`Rejected` > 最高活动代次），避免空闲会话覆盖正在组合中会话的 `Deferred` 回执。

## 3. 验证证据

| 验证项 | 覆盖内容 | 运行环境与结果 |
| --- | --- | --- |
| `new_sessions_inherit_latest_verified_snapshot_across_20_switches_without_polling` | 连续 20 次会话创建/关闭与焦点切换，`Arc` 指针恒定、无引用泄漏、零轮询即继承最新配置与用户词典 | Windows 本地 + Core CI (Windows/Ubuntu) + Native CI (Ubuntu/macOS) **通过** |
| `multi_session_receipt_preserves_deferred_session_until_idle_or_closed` | 会话 A 处于组合态（`Deferred`）与会话 B 空闲并存，聚合回执保留 `Deferred`，直至 A 收尾或关闭才收敛为 `Applied` | Windows 本地 + Core CI + Native CI **通过** |
| `production_snapshot_persists_across_20_session_switches_and_damaged_reload` | 固定 CC-CEDICT（`03891e9e7540...`）+ Unihan 生效后连续 20 次跨会话切换（指针同一 `Arc`、强引用有界）、损坏词典配置注入后新会话仍保持生产快照、拒绝退回 64 条原型词典 | Windows 本地 + Ubuntu Fcitx5 CI + macOS IMK CI **全部通过** |
| `adapters/linux/replay.cpp` | Fcitx5 首个上下文加载生产词库后，第二个新上下文激活瞬间即显示 `03891e9e7540`；焦点切换往返不丢失生产快照 | Ubuntu 24.04 Native CI (`48696768460`) **通过** |
| `adapters/macos/replay.m` | IMK 首个会话加载生产词库后，新建独立 `CloudleafDocumentSession` 无需等待即显示 `03891e9e7540` | macOS 15 Native CI (`48696768460`) **通过** |

> 仍保留既有 128 MiB 驻留预算约束：热切换至不同大型快照超预算时保持旧活动词典并提示 `ReloadRequired`。

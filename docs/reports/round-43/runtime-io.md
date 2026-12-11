# 运行时轮询、回执心跳与持久化成本审查报告

## 1. 审查范围与架构确认

逐一检查四处后台轮询与原子写入路径：

- `apps/cloudleaf-settings/src/runtime.rs`（`RuntimeSettingsWatch`）
- `apps/cloudleaf-settings/src/storage.rs`（`write_atomic`：临时文件 + `file.sync_all()` + Windows `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` / Unix `rename` + 父目录 `sync_all()`）
- `adapters/windows/isolated_settings.rs` & `adapters/windows/isolated_resources.rs`
- `adapters/native-core/src/product.rs`

**核心边界确认**：上述所有配置读取、词库校验与回执落盘均在独立后台线程完成，**绝不进入实时按键路径与原生 TSF/Fcitx5/IMK 编辑锁**。

## 2. 问题定位与保守优化

- **发现的实际资源开销**：
  1. 250ms 轮询读取数百字节 JSON（位于操作系统页缓存）CPU 开销极低，但 `cloudleaf-native-core` 每 250ms 无条件打开并校验整个用户词库目录存在不必要的重复读盘；
  2. 原 2 秒空闲保活心跳导致每个存活宿主每 2 秒执行 2 次 `write_atomic`（设置回执 + 资源回执，各含 `sync_all()` + 写穿替换）；4 个 Windows 应用并存时达 **4 次 fsync/秒**（240 次 fsync/分钟），即便输入状态完全静止。
- **本轮采取的保守优化（不取消任何原子写入、校验或损坏恢复）**：
  1. 在 `apps/cloudleaf-settings/src/runtime.rs`、`adapters/windows/isolated_settings.rs`、`adapters/windows/isolated_resources.rs` 与 `adapters/native-core/src/product.rs` 将空闲无变更保活心跳统一调整为 **4 秒**（远低于 `ACTIVE_FOR_MS = 10_000` / `ACTIVE_MS = 10_000` 活跃超时，留有 2.5 倍余量），**任何状态变更仍立即唤醒并落盘**，将静止态 `sync_all()` 磁盘屏障直接降低 **50%**；
  2. 在 `adapters/native-core/src/product.rs` 对用户词库目录增加元数据签名门禁（目录文件尺寸/修改时间无变化时跳过重复全量读盘，并保留 8 周期/2 秒定期复核及出错立即重检，避免漏检同时间戳改写）。

## 3. 实测数据（提交 `dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3`）

| 测量用例 | 场景 | 轮询次数 | 文件读取次数 | 静止态 `sync_all()` 写盘次数 | 关键结论 |
| --- | --- | --- | --- | --- | --- |
| `cloudleaf_settings::runtime::io_tests::round43a_multi_host_polling_and_heartbeat_fsync_are_bounded_and_cleanly_stopped` | **4 宿主并发**，静止 1.5s | 24（每宿主 6 次 / 250ms） | 24（每宿主 6 次小 JSON） | **0**（4s 心跳窗口内） | 状态变更在 <1s 内立即触发写入；`stop()` 后 4 线程全部干净退出并删除全部回执文件 |
| `cloudleaf_native_core::product_tests::runtime_background_io_is_bounded_and_key_path_performs_zero_disk_io` | 单共享运行时，静止 1.2s + 10 轮连续键入 `nihao`+`Esc` | 4（250ms 节拍） | settings=4, resource=4, **user=0** | **receipt=0, settings=0** | 元数据门禁将静止期用户词库读盘降至 0；实时按键路径 0 磁盘 I/O；销毁后线程干净退出 |

## 4. 未越界说明

本轮未引入跨平台 `inotify`/`FSEvents`/`ReadDirectoryChangesW` 文件监听重构（避免引入平台特有监听丢失与边缘事件复杂度），也未削弱原子写盘、SHA-256 校验与损坏回退；若后续 8h/24h 长测（Round 43B+）暴露更高多宿主 I/O 压力，再按实测数据评估事件监听优化。

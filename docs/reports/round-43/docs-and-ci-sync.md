# 顶层文档、小修复与三平台 CI 同步报告

## 1. 顶层文档同步

- **`README.md`**：更新为反映 `codex/integration-round21`（Round 42 / 43A）三平台共享核心、Windows TSF（含 `ITfDisplayAttributeProvider`）、Linux Fcitx5/GTK4（含剪贴板预览回退与模式持久化）、macOS IMK/AppKit（含选区覆写与多屏候选定位）、双向翻译与用户词典的真实工程状态；明确标注 `main` 仍保持 M1/M2 基线、真实桌面验收 `not-run/user-paused`、工件 `unsigned`、**CL-010 关闭**，不夸大受控验证为正式发行。
- **`docs/roadmap.md`**：升级至 v2.2，完整保留 50 项稳定需求 ID、F0/F1/F2/B 原则、正式语言质量门禁与 CL-010 门禁，对照列出 `main` 基线与集成分支进展及后续 Round 43B → Round 44 → CL-010 路线。
- **`docs/reports/cloudleaf-product-readiness.md`** 与 **`docs/reports/README.md`**：补充 Round 43A 入口与前置修复说明，全部 50 项需求状态保持诚实，无任何删除需求或虚高完成率操作。

## 2. 纳入本轮的三项小修复

1. **`scripts/dependency_scope.py` 纳入 `cloudleaf-native-core` 审计**：
   - 显式审计 `cloudleaf-native-core` 的传递闭包，确认其工作区依赖严格限定于输入核心 + `cloudleaf-translation-ipc` / `cloudleaf-translation-integrity`，外部依赖仅允许输入集 + IPC 集 + Unix `libc`，零 `candle-*`/`gemm`/`tokio`/`reqwest`/`rustls`/`sentencepiece-rs`；同时断言全部工作区 crate 均已纳入边界分类，防止未来新增 crate 漏审。
   - 新增 `tests/test_dependency_scope.py`（2 项单测，含负向依赖注入断言）。
2. **`adapters/settings-ui/bridge.{h,c}` 与 `request.h` / `linux.c` / `macos.m` 统一超时契约**：
   - 修复原 1500ms 固定超时短于 Linux `libsecret` 3000ms 超时的问题，建立三级超时：`CL_TIMEOUT_FAST_MS = 1500`（状态/本地配置）、`CL_TIMEOUT_SECRET_MS = 5000`（凭据查询/保存/删除）、`CL_TIMEOUT_SLOW_MS = 10000`（在线探测、资源核验/切换、词库导入/导出/恢复）。
   - 超时或帧异常后立即关闭并回收旧后台进程，记录 `last_timed_out` 并在 GTK4 / AppKit 界面明确提示断开旧连接以防迟到回执错位或重复执行。
3. **Fcitx5 模式按输入上下文持久化**：见 [gnome-clipboard.md](gnome-clipboard.md)。

## 3. CI 同步与精确提交验证

更新 `.github/workflows/ci.yml` 与 `.github/workflows/native-platforms.yml`：
- 消除旧 Round 42 标识，统一产出 `r43a.<run>` 工件与 `integration-round43a-{windows,linux}`；
- 纳入 `docs/reports/round-42/design.md` 与 `docs/reports/round-43/design.md`；
- 在 Ubuntu Fcitx5 与 macOS IMK 两个 Native CI 中新增 `production_snapshot_persists_across_20_session_switches_and_damaged_reload`，在 Ubuntu Fcitx5 CI 新增 `gtk4-preview` 与 `fcitx-no-protocol` 专项；
- 权限严格保持 `permissions: contents: read`，未扩大写权限。

### 3.1 最终归档提交 `9feb891d7b4d1987a1d903a4b77c0dca73267b70` 精确 CI 与三平台工件

| Workflow | Run ID | Job | Job ID | 绑定 HEAD | 结论 |
| --- | --- | --- | --- | --- | --- |
| Core CI | `48700829970` | `core (windows-latest)` | `149699697341` | `9feb891d7b4d1987a1d903a4b77c0dca73267b70` | **success** |
| Core CI | `48700829970` | `core (ubuntu-latest)` | `149699696862` | `9feb891d7b4d1987a1d903a4b77c0dca73267b70` | **success** |
| Native adapter builds | `48700829879` | `fcitx5` (Ubuntu 24.04) | `149699697020` | `9feb891d7b4d1987a1d903a4b77c0dca73267b70` | **success** |
| Native adapter builds | `48700829879` | `inputmethodkit` (macOS 15 / SDK 15.5) | `149699696551` | `9feb891d7b4d1987a1d903a4b77c0dca73267b70` | **success** |

原始日志核验：`logs-48700829970.zip`（259,864 B，SHA-256 `e1d501609a2fd7f13b01e48e32e89d0b559c48a2c7cb9de4bdf1ec1f0a0beece`）、`logs-48700829879.zip`（166,579 B，SHA-256 `3ed94102de80e8bd5a4aa1c35ae3f6ddbde3136abac56579f7ca528148f22d95`），CRC 全部通过。

| 平台 | 架构 | 最终发行 ZIP（`9feb891`） | 大小 (bytes) | ZIP SHA-256 | Manifest SHA-256 (schema 3, `unsigned`) | Round 42 → 43A 隔离演练 |
| --- | --- | --- | --- | --- | --- | --- |
| `windows-tsf` | `x86_64` | `cloudleaf-r43a.190-windows-tsf-x86_64.zip` | 16,310,281 | `d407921b93119ce1ff8a8966751ae69aa4840f8aeb009c26f56fe75f27d64237` | `ac36aa4b36a04329c512ecc967cf8bb74c8325fdc239999990404fbdd0c85f64` (2,999 B) | **通过** |
| `linux-fcitx5` | `x86_64` | `cloudleaf-r43a.12-linux-fcitx5-x86_64.zip` | 17,820,224 | `7e7967ff0fdaa009199f0ed29eb0b2d0949e8b4952bd520accd0eacafc68ae7d` | `ba469b6f67eced0d11cc4e41f1580379afec45a9e6f7a28567cacb6dc4abf2d1` (3,989 B) | **通过** |
| `macos-inputmethodkit` | `arm64` | `cloudleaf-r43a.12-macos-inputmethodkit-arm64.zip` | 15,696,837 | `f137b92e4183e083fd8ecbb21efbb96e344df807b95e0e30d2749b32229c299c` | `21501ba4e01b5499924b8adcc9a3319555d0c3fa0bc303915d73c26f7fb36471` (3,291 B) | **通过** |

### 3.2 前置实现提交 `dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3` CI 记录（历史保留）

| Workflow | Run ID | Job | Job ID | 结论 |
| --- | --- | --- | --- | --- |
| Core CI | `48696768532` | `core (windows-latest)` | `149685844317` | **success** |
| Core CI | `48696768532` | `core (ubuntu-latest)` | `149685844667` | **success** |
| Native adapter builds | `48696768460` | `fcitx5` (Ubuntu 24.04) | `149685844331` | **success** |
| Native adapter builds | `48696768460` | `inputmethodkit` (macOS 15 / SDK 15.5) | `149685844048` | **success** |

前置实现阶段独立发行 ZIP（全部 `unsigned`，已由 `9feb891` 最终工件接替）：
- `windows-tsf`：`cloudleaf-r43a.189-windows-tsf-x86_64.zip`（16,310,281 B，ZIP SHA-256 `584e74f37957586872bbc85d6da1146503e6113f41ec09898c58cef39f05a1c4`，manifest SHA-256 `d0f5d05226adede09d1dddacf6bb24d2e9f0664e804d4d2511557eeb1d9b482e`）
- `linux-fcitx5`：`cloudleaf-r43a.11-linux-fcitx5-x86_64.zip`（17,820,225 B，ZIP SHA-256 `4b16927d24c9b22dda340c909ec74bfa320d2d129028bf1569a3ceb69b2d0f96`，manifest SHA-256 `22f678464eaab696aa9c32e0c4e973b0c5a72d1e9aa75409c6113774065a9afd`）
- `macos-inputmethodkit`：`cloudleaf-r43a.11-macos-inputmethodkit-arm64.zip`（15,696,840 B，ZIP SHA-256 `d51d91ba41ed3d84f68e95cc6a5099c0d9d38c24592195ad4a9c0121668fb0a8`，manifest SHA-256 `6ead499cde900e6517f913d2f25f1d4767ebcc34161de79db52452beba7d4f6a`）

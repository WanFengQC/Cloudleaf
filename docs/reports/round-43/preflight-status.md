# Round 43A 三平台真实验收前置修复总状态

- 分支：`codex/integration-round21`
- 基线提交：`a152f2a363bda6960d6322dbb45cf3e5ee0bca0f`（Round 42）
- 冻结设计提交：`ddae7288d05a1d2a67110faa22d8aed0b35be37a`
- 实现提交：`dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3`（Core CI `48696768532` / Native CI `48696768460`）
- 最终归档交付提交：`9feb891d7b4d1987a1d903a4b77c0dca73267b70`（Core CI `48700829970` / Native CI `48700829879`，仅在 `dd9abf4` 基础上新增 `docs/reports/` 归档报告，未改动任何业务源码）
- 核心默认与放行门禁保持：
  - Rust MSRV `1.90.0`（edition 2024）、默认 `lexical` 与 `Greedy`、默认 Worker 策略、研究资源默认关闭、在线翻译默认关闭、ABI 2 与 `ResourceState` 序列化契约不变；
  - 真实桌面：`not-run/user-paused`；
  - 三平台发行工件：`unsigned`；
  - CL-010：`closed`；
  - 正式语言质量指标：Top-1 = `null`、Top-5 = `null`、MRR = `null`、现代词频 = `unknown`。

## 1. 工程验证汇总（区分实现提交 `dd9abf4` 与最终归档提交 `9feb891`）

| 验证类别 | 绑定提交 | 结果 | 关键统计与证据 |
| --- | --- | --- | --- |
| 本地 16 项标准检查 | `dd9abf4` | **16/16 通过** | `git diff --check`、`cargo fmt`、`cargo clippy -D warnings`、Rust **591 passed / 0 failed / 20 ignored**、doc tests、release build、`check_workspace.py`（含 `cloudleaf-native-core` 边界审计）、Python **243 passed**、Windows & 翻译 RustSec/许可审计、基准与算法基线、offline vendor 审计 |
| 本地既定 8 项专项 | `dd9abf4` | **8/8 通过** | 受控 TSF 双向翻译 COM 回放、候选释义 Broker、生产词库冷恢复/切换/双进程生命周期、原生生产词典回放、固定研究语义索引回放 |
| 本地新增 5 项 Round 43A 专项 | `dd9abf4` | **5/5 通过** | 20 次跨会话生产词库切换与损坏回退、`ITfDisplayAttributeProvider` 组合属性应用与降级、TSF 注册逆序回滚、4 宿主运行时 I/O 有界测试、历史档案基线完整重验（8,790 历史原件 / 0 错误） |
| 实现阶段 Core CI (`48696768532`) | `dd9abf4` | **2/2 Job 成功** | `core (windows-latest)` (`149685844317`)、`core (ubuntu-latest)` (`149685844667`) |
| 实现阶段 Native CI (`48696768460`) | `dd9abf4` | **2/2 Job 成功** | `fcitx5` (`149685844331`)、`inputmethodkit` (`149685844048`) |
| 最终归档历史检查 (`--check-baseline`) | `9feb891` | **通过（0 错误）** | 8,790 份历史原件 SHA-256 与 43 个轮次目录全部核验一致 |
| **最终交付 Core CI (`48700829970`)** | **`9feb891`** | **2/2 Job 成功** | `core (windows-latest)` (`149699697341`, `success`)、`core (ubuntu-latest)` (`149699696862`, `success`)；原始日志 `logs-48700829970.zip`（259,864 B, SHA-256 `e1d50160...`） |
| **最终交付 Native CI (`48700829879`)** | **`9feb891`** | **2/2 Job 成功** | `fcitx5` (`149699697020`, `success`, Ubuntu 24.04 + Fcitx5 5.1.7 + GTK4)、`inputmethodkit` (`149699696551`, `success`, macOS 15 + SDK 15.5 + AppKit)；原始日志 `logs-48700829879.zip`（166,579 B, SHA-256 `3ed94102...`） |
| **最终三平台独立发行 ZIP 与升级/回滚演练** | **`9feb891`** | **3/3 平台通过** | `windows-tsf` (`r43a.190`, SHA-256 `d407921b...`, manifest `ac36aa4b...`)、`linux-fcitx5` (`r43a.12`, SHA-256 `7e7967ff...`, manifest `ba469b6f...`)、`macos-inputmethodkit` (`r43a.12`, SHA-256 `f137b92e...`, manifest `21501ba4...`)；全部 `unsigned`，CRC、schema 3 `manifest.json` 及 Round 42 → Round 43A 安装/升级/跨平台拒绝/损坏拒绝/回滚/用户迁移/卸载演练通过 |

## 2. 十项必答问题明确答复

1. **Windows TSF 是否已正确实现显示属性提供者？**
   **是（受控 COM 验证通过，真机未注册）。** 已在 `adapters/windows/display_attribute.rs` 与 `adapters/windows/service.rs` 完整实现 `ITfDisplayAttributeProvider`、`IEnumTfDisplayAttributeInfo`、`ITfDisplayAttributeInfo`（`INPUT_ATTRIBUTE_ID`，虚线下划线 `TF_LS_DOT` + `TF_ATTR_INPUT`），支持在尚未调用 `ITfTextInputProcessor::Activate` 时通过 `DllGetClassObject` / 类工厂查询与枚举；在读写编辑会话中向组合 range 写入 `GUID_PROP_ATTRIBUTE`，提交或失焦前清除，并在宿主不支持属性接口时静默安全降级；同时已登记 `GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER` 并通过逆序回滚单元测试。详见 [windows-tsf.md](windows-tsf.md)。

2. **现代应用支持能力是否已经得到实际证明？**
   **否，本轮有意未声明。** 按已批准设计决策，本轮**未注册** `GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT` 与 `GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT`。在隔离真机 UWP / 现代应用兼容与标准 `GUID_LBI_INPUTMODE` 语言栏项尚未实机验证前，保持未声明状态，不机械填写未经证明的能力声明。

3. **Linux/macOS 新会话是否立即继承最后一个生产资源快照？**
   **是。** 已在 `adapters/native-core/src/product.rs` 将已核验生产资源快照保存于运行时共享状态，新建 `CloudleafSession` 时直接克隆 `Arc<Resource>` 与当前 `InputPreferences`，立即返回已核验的 CC-CEDICT/Unihan 快照（不重读磁盘、不重建索引、不阻塞焦点回调）；同时修复 `exchange.active` 单槽互相覆盖，改为按会话 ID 聚合多会话回执。详见 [shared-resource-snapshot.md](shared-resource-snapshot.md)。

4. **切换应用是否还会重新使用 64 条原型词典？**
   **不会（生产快照已核验生效后）。** 一旦 `verified_production` 为真，新会话、20 次连续焦点/应用切换、以及损坏配置重载均保持上一个已核验生产快照或返回 `ReloadRequired`/`Rejected`，禁止回退到 64 条内嵌应急词典；64 条应急词典仅允许在尚无任何有效生产快照的首次冷启动期间使用。已在 Windows 本地测试、Ubuntu Fcitx5 CI 与 macOS IMK CI 全部通过验证。

5. **GNOME 46 是否能通过 GTK4 预览窗口安全复制？**
   **工程回退链路已在隔离环境验证，真实 GNOME 46 Wayland 桌面实机复制仍待 Round 43B。** 保留全部 X11 与 `ext-data-control-v1`/`wlr-data-control-v1` 直接路径；在缺少 Data Control 协议（`Result::NoProtocol`）时，Fcitx5 通过私有 `socketpair` 与版本化有界二进制帧（上限 64 KiB，拒 NUL/非法 UTF-8，无命令行/环境变量/临时文件泄露）启动单实例 `cloudleaf-settings-ui --clipboard-preview`，由用户显式点击「复制译文」后调用 `gdk_clipboard_set_text`。Ubuntu CI 已验证零自动复制、7 项非法帧拒绝、5 组样本真实 GTK4 Xvfb 剪贴板读回、单实例替换、失焦存活及缺失预览程序降级提示。真实 GNOME 46 实机交互严格保留为 `not-run`（Round 43B）。详见 [gnome-clipboard.md](gnome-clipboard.md)。

6. **macOS 候选定位问题是否真实复现？**
   **是，已定位并复现两处真实源码缺陷。** 审计与回放确认 `adapters/macos/main.m` 存在两处确定性问题：(a) `NSIsEmptyRect(anchor)` 将常见的零宽竖线光标矩形（`width == 0, height > 0`）误判为空并放弃定位；(b) `NSIntersectsRect(screen.frame, anchor)` 对零宽矩形返回 `NO`，导致副屏（含负坐标左/下副屏）上的候选窗被拉回主屏；此外 `replay.m` 先前未实现 `attributesForCharacterIndex:lineHeightRectangle:`，使 CI 从未覆盖定位路径。现已改为纯几何函数 `cloudleafPlaceCandidateOrigin`（支持零宽光标、五屏含负坐标、最近屏收敛、底边向上翻转、非法零矩形隐藏不跳左下角）与组合末尾索引回退至 0，并在 macOS 15 CI 中通过 10 项坐标矩阵回放。详见 [macos-imk.md](macos-imk.md)。

7. **macOS 选区替换是否出现字符丢失，修复证据是什么？**
   **选区翻译替换 15 项矩阵未复现字符丢失，但普通输入覆写选区存在真实阻断缺陷并已修复。** (a) 先前 `handleEvent:client:` 在 `selection.length != 0` 时直接返回 `NO`，导致用户在选中文本上直接输入中文拼音或中文标点时，选区被首字符按英文透传覆写而非起拼替换；现已修复并通过 macOS CI 回放（中文起拼覆写 + 标点覆写均保持完整 UTF-16 范围）；(b) 对 `selectedText:range:` / `stillOwnsTask:` / `confirmTask:` / `publishTo:` 补充非法孤立 UTF-16 代理项拒绝保护，并在 macOS 15 CI 通过 15 项选区替换完整性矩阵（ASCII、中英混合、中文标点、Emoji、UTF-16 代理对、组合字符、反向规范化、跨行、多段、中途改文、同文移位、失焦、文档关闭、迟到结果、重复确认），全部维持 `Unknown`、无丢字、无越界、无自动重试与自动学习。详见 [macos-imk.md](macos-imk.md)。

8. **250ms 轮询和 2 秒 fsync 是否有实际资源问题？**
   **存在可量化的多宿主 `sync_all()` 放大开销，已做保守优化并实测验证。** 250ms 缓存读盘本身开销极低且完全隔离在后台线程（实时按键路径实测 0 磁盘 I/O），但每宿主每 2 秒触发一次 `write_atomic`（含 `sync_all()` 及 Windows `MOVEFILE_WRITE_THROUGH`）在多应用并存时会线性倍增磁盘屏障。本轮在不降低原子写入与损坏恢复的前提下，将三处空闲无变更保活心跳统一调整为 4 秒（仍在 10 秒存活窗口 `ACTIVE_FOR_MS` 内且状态变更立即落盘），并在 `cloudleaf-native-core` 对用户词库目录增加元数据门禁。实测 4 宿主 1.5 秒静止期 `idle_writes=0`，`cloudleaf-native-core` 1.2 秒静止期 `user_reads=0, receipt_writes=0, settings_writes=0`。详见 [runtime-io.md](runtime-io.md)。

9. **README、路线图和 CI 是否已经与 Round 42/43A 成果同步？**
   **是。** 已同步 `README.md`、`docs/roadmap.md`、`docs/reports/cloudleaf-product-readiness.md`、`docs/reports/README.md`、`.github/workflows/ci.yml` 与 `.github/workflows/native-platforms.yml`（统一采用 `r43a` 工件版本与命名，纳入 `round-42/design.md` 与 `round-43/design.md`，保留 `permissions: contents: read`、`main` 基线说明、50 项稳定需求 ID 与 `CL-010` 关闭声明）。同时纳入三项小修复：`dependency_scope.py` 审计 `cloudleaf-native-core`、`bridge.c` 分级超时（1500/5000/10000ms）与断连防错位、Fcitx5 按上下文保持中英文模式。详见 [docs-and-ci-sync.md](docs-and-ci-sync.md)。

10. **哪些问题还需要真实桌面授权？**
    以下外部阻塞项（类别 B）在本轮继续保持 `not-run` / `blocked`，进入 Round 43B 后需用户批准隔离环境与外部授权才能执行：
    - 隔离 Windows 测试环境及回滚授权：真实 TSF 注册/激活、记事本/浏览器/办公软件/Electron/多行编辑器验收、真实读屏/DPI/多屏布局、`IMMERSIVESUPPORT`/`SYSTRAYSUPPORT` 实机评估；
    - Linux 真实桌面环境：GNOME 46 Wayland、KDE Plasma Wayland、Sway 与 X11 下的 GTK/Qt/浏览器实机验收与实际剪贴板交互；
    - macOS 真实测试设备及授权：TextEdit/Notes/Safari/Chrome 实机 IMK 生命周期、多屏候选定位与选区替换验收；
    - 正式发行签名与公证：Windows Authenticode、Linux 发布清单签名、Apple Developer ID / Hardened Runtime / Notarization；
    - 正式语言质量与数据授权：229 条读音人工审核、独立人工 Gold/双审/仲裁、Heldout 独立保管、正式现代词频、正式双语语义内容与离线模型分发许可；
    - 获批隔离环境下的 8 小时与 24 小时长期运行稳定性测试。

## 3. 分支与保护状态核验

- 唯一变更分支：`codex/integration-round21`（仅快进推送）
- `main`：`a564fd47b0f054ff360592af3ccb8d744021160f`（未修改）
- 其他 6 条受保护分支（`codex/cl007-009-contracts`、`codex/cl007-windows`、`codex/cl008-search`、`codex/cl009-data`、`codex/input-round14`、`codex/translation-round11`）：全部未修改
- PR #1–#5：全部保持 `open` + `draft: true`，未合并，未创建 PR #6

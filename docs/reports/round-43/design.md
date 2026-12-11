# Round 43A 三平台真实验收前置修复设计

基线提交为 `a152f2a363bda6960d6322dbb45cf3e5ee0bca0f`（分支 `codex/integration-round21`）。`main` 保持 `a564fd47b0f054ff360592af3ccb8d744021160f`，PR #1—#5 保持开放 Draft，不创建新 PR。本轮不执行真实系统安装、TSF 注册、系统输入法激活或真实桌面验收；真实桌面保持 `not-run/user-paused`，CL-010 保持关闭，所有发行工件保持 `unsigned`。

本轮聚焦 Round 42 审计确认的原生兼容性与生命周期阻塞，不开展算法调优（F2），保持默认 `lexical` 排序、默认离线 Greedy 推理、默认 Worker 策略、研究资源默认关闭、在线翻译默认关闭及 Rust MSRV 1.90.0。

## 1. Windows TSF 显示属性提供者与注册合同

### 1.1 显示属性提供者

在 `adapters/windows/` 新增独立显示属性模块 `display_attribute.rs`，由 `Service`（`adapters/windows/service.rs`）实现并经 `DllGetClassObject` 暴露：

- 实现 `ITfDisplayAttributeProvider`、`IEnumTfDisplayAttributeInfo` 与 `ITfDisplayAttributeInfo`。
- 固定组合显示属性 GUID：`{6FE409B0-AF3E-4B99-9631-278CA331FE2D}`，描述为“云笺输入组合”，默认属性为标准输入态（`TF_ATTR_INPUT`、虚线下划线 `TF_LS_DOT`、系统默认前景色与背景色）。支持 `GetAttributeInfo`、`SetAttributeInfo` 与 `Reset`。
- **无激活依赖**：TSF 或宿主可能在调用 `ITfTextInputProcessor::Activate` 之前单独 `QueryInterface(IID_ITfDisplayAttributeProvider)`，`EnumDisplayAttributeInfo` 与 `GetDisplayAttributeInfo` 不依赖活动输入会话或 `ITfThreadMgr`，并独立持有模块对象租约以维护 `DllCanUnloadNow`。
- **编辑会话应用与撤销**（`adapters/windows/session.rs`）：
  - 通过 `ITfCategoryMgr::RegisterGUID` 解析 `TfGuidAtom`（受控测试允许显式注入模拟 atom）。
  - 在读写编辑锁内创建或更新非空组合文本后，对当前组合 range 的 `GUID_PROP_ATTRIBUTE` 写入 `VT_I4` 类型的 `TfGuidAtom`。
  - 在提交最终文本前、取消清空组合前与 `OnCompositionTerminated` 清理前，调用 `ITfProperty::Clear` 撤销显示属性，不让下划线残留在最终提交文本上。
  - **安全降级**：若宿主或受控文档不支持 `ITfCategoryMgr`、`GetProperty(&GUID_PROP_ATTRIBUTE)`、`SetValue` 或 `Clear`（如返回 `E_NOTIMPL`），忽略显示属性错误并继续完成组合与提交，绝不阻断输入或将正常写入误判为 `Unknown`。

### 1.2 系统能力声明与注册回滚

- `adapters/windows/registration.rs` 新增 `GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER` 类别注册，与 `GUID_TFCAT_TIP_KEYBOARD`、`GUID_TFCAT_TIPCAP_UIELEMENTENABLED` 一并纳入原子注册、任一步失败逆序回滚与卸载逆序清理。
- 本轮**暂不声明** `GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT` 与 `GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT`：沉浸式能力需待真实 Win11 AppContainer/UWP 沙箱实测；系统托盘能力需待补齐标准 `GUID_LBI_INPUTMODE` 项及实际兼容性证据后再决定是否声明。
- COM 服务与语言 Profile 显示名统一更新为“云笺 Cloudleaf 输入服务”与“云笺 Cloudleaf”，移除“原型”字样。
- 通过抽象注册后端接口在单元测试中验证 COM 预留、Profile 注册/启用、三项类别、每一步失败逆序回滚、重复注册拒绝与逆序卸载；不操作真实系统注册表。

## 2. Linux / macOS 共享生产资源快照与多会话回执

- 严格保持 `adapters/native-core/include/cloudleaf_native.h` 的 ABI 2 布局、函数签名及枚举数值不变，保持 `apps/cloudleaf-settings/src/resources.rs` 的 `ResourceState` 枚举名称与序列化格式（含 `Deferred`）向后兼容。
- `adapters/native-core/src/product.rs` 中 `Host` / `Exchange` 持有一个最新已核验 `Update`（包含通过 `Arc` 共享的 `SearchSnapshot`、`LanguageSnapshot`、`Resource`、`ResourceState` 和已验证 `InputPreferences`）以及是否已激活过生产资源的标记：
  - `cloudleaf_session_open` 创建新会话时，立即非阻塞读取 `Exchange` 中最新的已核验快照与偏好设置，通过 `Arc` 零拷贝共享初始化 `InputEngine`，不读取磁盘、不重建索引、不等待后台 Worker、不阻塞焦点回调。
  - 仅在首次冷启动且尚无任何有效生产快照时使用内嵌 64 条应急词典（`StartupFallback` / `Preparing`）。
  - 一旦生产词库已核验生效，后续配置损坏、用户词库繁忙或新会话创建均不得回退到 64 条原型词典；继续沿用上一个已核验生产快照并通过状态字段报告 `Rejected` / `ReloadRequired` / `Recovered` 与真实 SHA-256。
- **多会话回执隔离**：将 `Exchange.active` 由单槽改为按 `session_id` 索引的存活会话表，在 `Session` 释放时清理本会话槽位；后台发布回执时聚合全部存活会话状态，防止多窗口或多客户端轮询互相覆盖活动修订与资源状态。

## 3. GNOME 46 Wayland 剪贴板安全回退

- 完整保留现有 X11 CLIPBOARD、Wayland `ext-data-control-v1` 与 `wlr-data-control-v1` 直接复制路径及 Round 42 全部五组夹具。
- 当 `cloudleaf-clipboard-owner` 返回 `Result::NoProtocol`（Wayland Registry 未广告上述两种 Data Control 协议）时，Fcitx5 不得报告后台复制成功，而是转入安全回退路径：
  - 复用已有发行二进制 `cloudleaf-settings-ui`（新增 `--clipboard-preview` 模式），不新增独立二进制、不改变 schema 3 发行组件清单。
  - Fcitx5 复核当前 Task ID、非空合法 UTF-8 结果、上下文与敏感输入状态后，通过私有 `socketpair` 发送固定版本化有界帧：`[4 字节总长 BE][version=1 (u32 BE)][task_id (u64 BE)][text_len (u32 BE)][UTF-8 正文]`，正文上限 64 KiB，拒绝空串、NUL 与非法 UTF-8；不经命令行、环境变量、临时文件或 Shell 拼接传递正文。
  - Fcitx5 最多维护一个活动预览进程，重复打开时回收上一实例；预览窗口只保存该份已验证只读结果快照，不持有原文档写事务，即使原 Fcitx5 上下文失焦用户仍可复制。
  - GTK4 预览窗口（`adapters/settings-ui/linux.c`）展示只读译文与显式“复制译文”“关闭”按钮，**不自动复制、不自动粘贴、不读取原剪贴板**；仅在用户明确点击“复制译文”时调用标准 `gdk_clipboard_set_text` 写入剪贴板并反馈成功或失败。
  - 若 `cloudleaf-settings-ui` 缺失或启动失败，Fcitx5 明确提示当前合成器不支持后台剪贴板且缺少 GTK4 预览程序，绝不伪造成功。
- **验收边界**：Round 43A 在隔离无 Data Control Wayland 协议桩中验证回退触发与私有协议边界，并在 Xvfb + GTK4 真实窗口中验证 GDK Clipboard 写入与逐字节读回；真实 GNOME 46 Mutter 交互复制保留为 Round 43B `not-run`。

## 4. macOS IMK 选区覆写、候选定位与完整回放

- **常规输入选区覆写**（`adapters/macos/main.m`）：解除 `handleEvent:client:` 在 `selection.length != 0` 时直接返回 `NO` 的限制。允许记录非空选区作为 `_insertionAnchor`；仅当共享 Rust 核心实际消费该按键（`cloudleaf_session_key` 返回 1）时，才以 `_insertionAnchor` 替换选区并建立组合文本，避免中文首字母作为英文漏入并吞掉选区；未消费键仍原样返回 `NO`。
- **候选窗口坐标与多屏判定**（`adapters/macos/main.m`）：
  - 保持 `IMKTextInput` 原生 Cocoa 屏幕坐标语义（`attributesForCharacterIndex:lineHeightRectangle:` 使用相对 marked text 索引并返回屏幕坐标系 `NSRect`，不盲加常量偏移）。
  - 修正 0 宽光标竖线被 `NSIsEmptyRect` 误拒以及被 `NSIntersectsRect` 误判回主屏的问题：允许 `width == 0 && height > 0` 的标准竖线光标矩形，按锚点坐标匹配目标屏幕可见区（含左/右/上/下及负坐标副屏），对越界索引（`cursor_utf16 == marked.length`）回退查询前一位字符或 `0`；矩形完全退化且不可定位时安全隐藏，不跳到主屏左下角。
  - 抽取纯定位辅助函数，在 `adapters/macos/replay.m` 实现完整 `attributesForCharacterIndex:lineHeightRectangle:`，覆盖主屏、四方向副屏、负坐标、Retina/缩放、顶部/底部光标、多行/滚动与隐藏无迟到定位。
- **选区替换完整性**（`adapters/macos/replay.m`）：补齐 15 类样本（ASCII、中英混合、中文标点、Emoji、UTF-16 代理对、组合字符、反向选区、跨行、多段编辑、翻译期间选区变动、同文异位、失焦、关闭、迟到结果、重复点击确认），继续严格保留 `Unknown` 语义，不自动重试、不自动学习。

## 5. 三项工程小修复与运行时 I/O 审查

- **依赖边界审计**（`scripts/dependency_scope.py`）：将 `cloudleaf-native-core` 纳入输入依赖边界审计，验证其传递闭包不链接翻译提供者、推理引擎或网络栈，同时保持 Windows/Linux/macOS 许可审计门禁准确。
- **Unix 设置桥接统一超时合同**（`adapters/settings-ui/bridge.h` / `bridge.c` / `linux.c` / `macos.m`）：
  - 统一分级超时：普通本地状态/刷新 1500 ms；系统凭据操作（覆盖 `libsecret` 3000 ms 上限）5000 ms；网络探测、大词典校验与导入导出 10000 ms。
  - 单次请求超时后将当前 IPC 会话标记失效并立即关闭子进程句柄，防止超时后后台迟到响应与后续请求帧错位或触发重复操作，UI 明确报告超时并允许安全重连刷新。
- **Linux Fcitx5 获焦模式持久化**（`adapters/linux/cloudleaf.cpp`）：
  - 模式持久化范围为**单个 `InputContext` 的生命周期**（默认中文，不同应用上下文彼此独立，密码/敏感上下文始终禁用）。
  - `ContextState` 记录该上下文最后一次明确选择的 `englishMode`；失焦清理临时 Rust `Session` 后再次获焦重建 `Session` 时自动恢复该模式，不再强制重置回中文。
- **轮询与持久化成本审查**（`apps/cloudleaf-settings/src/runtime.rs`、`adapters/native-core/src/product.rs`、`adapters/windows/isolated_settings.rs`、`adapters/windows/isolated_resources.rs`）：
  - 先通过受控指标统计 250ms 轮询、读盘、回执写盘与 `sync_all()` 次数及多宿主总量，确认实时按键与编辑锁路径 0 次磁盘 I/O。
  - 在不削弱原子写入、损坏恢复与 10 秒存活判定的前提下：为 `native-core` 后台文件检查增加元数据变化门禁（未变时跳过全量读盘与用户词库 SHA 重算），并将无状态变化时的空闲心跳周期由 2 秒调整为 4 秒（变化时立即写入），并如实记录测量结果。

## 6. 顶层文档、CI 与交付边界

- 同步更新 `README.md`、`docs/roadmap.md`、`docs/reports/cloudleaf-product-readiness.md`、`docs/reports/README.md` 及 `.github/workflows/ci.yml`、`.github/workflows/native-platforms.yml`（同步至 Round 43A 标识、`r43a.*` 工件版本及本轮设计清单，保持 `contents: read` 最小权限）。
- 所有 8,790 份历史归档文件与原始 SHA-256 保持不动；本轮新增 `docs/reports/round-43/` 完整报告及 `.local/round43a-delivery-receipt.json`。

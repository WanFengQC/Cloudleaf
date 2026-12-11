# Windows TSF 显示属性提供者与注册能力报告

## 1. `ITfDisplayAttributeProvider` 实现与行为

新增 `adapters/windows/display_attribute.rs` 并接入 `adapters/windows/service.rs` 与 `adapters/windows/session.rs`：

- **COM 接口完整实现**：`Service` 同时实现 `ITfDisplayAttributeProvider`，公开 `EnumDisplayAttributeInfo` 与 `GetDisplayAttributeInfo`；独立对象实现 `IEnumTfDisplayAttributeInfo`（`Clone` / `Next` / `Reset` / `Skip`，严格返回 `S_OK` 与 `S_FALSE`）及 `ITfDisplayAttributeInfo`（`GetGUID` / `GetDescription` / `GetAttributeInfo` / `SetAttributeInfo` / `Reset`）。
- **无激活前置依赖**：属性枚举器与属性对象均独立持有 DLL `Lease`（正确约束 `DllCanUnloadNow`），在 TSF 尚未调用 `ITfTextInputProcessor::Activate` 前即可通过 `DllGetClassObject` / `IClassFactory` 创建并查询，未知 GUID 返回 `E_INVALIDARG`，空指针返回 `E_POINTER`。
- **显示属性定义**：`INPUT_ATTRIBUTE_ID`（`{6fe409b0-af3e-4b99-9631-278ca331fe2d}`），描述 `"云笺输入组合"`，默认样式采用虚线下划线（`TF_LS_DOT`、`TF_ATTR_INPUT`、沿用系统前景色/背景色 `TF_CT_NONE`）。
- **编辑会话属性应用与安全降级**：
  - `Service::Activate` 通过 `CLSID_TF_CategoryMgr` 向系统注册 `INPUT_ATTRIBUTE_ID` 获取 `TfGuidAtom`；不可用时记录 `None` 静默降级。
  - 在有效读写编辑会话内创建/更新组合文本后，通过 `GUID_PROP_ATTRIBUTE` 写入属性原子；提交候选或撤销组合前调用 `clear_from_range` 清除属性；`Cleanup` 在 `unknown_text == true`（`erase == false`）时保持绝不调用 `GetRange()` 的既定安全不变量。
  - 宿主不支持 `GetProperty(&GUID_PROP_ATTRIBUTE)`（返回 `E_NOTIMPL`）或 `SetValue` 失败（返回 `E_FAIL`）时静默降级，不阻断输入、不将宿主置入隔离态、不影响提交结果。

## 2. 系统能力类别与显示名称审查

- **已登记类别（`adapters/windows/registration.rs`）**：
  - `GUID_TFCAT_TIP_KEYBOARD`
  - `GUID_TFCAT_TIPCAP_UIELEMENTENABLED`
  - `GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER`（本轮新增）
- **暂不声明的类别**：
  - `GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT`：尚未在隔离真机完成现代/商店应用及沙箱兼容性验收，暂不声明。
  - `GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT`：尚未补齐标准 `GUID_LBI_INPUTMODE` 语言栏项及真实托盘交互验证，暂不声明。
- **注册显示名称更新**：COM 类名称与语言配置文件显示名称统一更新为 `"云笺 Cloudleaf 输入服务"` 与 `"云笺 Cloudleaf"`，移除旧 `"原型"` 字样。

## 3. 注册事务与逆序回滚验证

将注册表/TSF 注册操作抽离为 `RegistryOps` trait（生产实现 `SystemOps` 保持不执行真实系统注册），并新增覆盖全部事务分支的单元测试：

- 正常注册顺序：COM `InprocServer32` → `RegisterProfile` → 全部类别注册；卸载严格逆序清理（类别 → Profile → COM）。
- 重复注册检测：已存在同 `SERVICE_ID` 键时拒绝覆盖且不触碰已有 COM 项。
- 部分注册失败逆序回滚：逐一注入每个步骤失败（含 Profile 注册失败、第 1/2/3 个类别注册失败），验证已成功步骤全部按逆序回滚，无残留注册项。

## 4. 受控 COM 专项验证证据（不冒充真实 Windows 应用验收）

在提交 `dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3` 上通过：

- `cargo test -p cloudleaf-windows-ime --lib --locked --offline display_attribute`（3/3 通过）：
  - `provider_is_queryable_before_activate_and_enumerates_input_attribute`（含原始 COM 虚表精确 `S_OK`/`S_FALSE` 及 `DllCanUnloadNow` 计数验证）
  - `composition_applies_updates_and_clears_display_attribute_across_commit_and_focus_switch`（含组合增长更新、提交清属性、失焦清理、迟到 `OnCompositionTerminated` 隔离与外部终止清属性）
  - `unsupported_display_attribute_property_degrades_safely_without_blocking_commit`（`E_NOTIMPL` 与 `E_FAIL` 两种降级路径）
- `cargo test -p cloudleaf-windows-ime --lib --locked --offline registration`（含完整事务、重复拒绝、每步故障逆序回滚与卸载清理）。
- 既有 168 项 `cloudleaf-windows-ime` 单元测试 + 6 项 Windows 受控 COM/资源/双向翻译专项回归全部通过。

> 真实系统 TSF 注册、激活及第三方 Windows 应用（记事本、Edge/Chrome、Word、Electron、多行编辑器）验收本轮未执行，留待 Round 43B。

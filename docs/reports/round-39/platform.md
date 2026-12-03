# Round 39 Windows 候选和提交

本轮补齐 REQ-WIN-02 的应用代绘入口，并推进 REQ-WIN-03 的候选布局和过期回调隔离。两项的真实应用验收均为 `manual-not-run`。

## 实际实现

- `adapters/windows/candidate.rs` 在应用接管 TSF 绘制时，把“提交原文”作为语言候选后的独立操作。候选为空时仍可通过该条目提交当前原文。正常候选的次序、稳定 ID 和键盘数字映射来自核心帧；附加操作只进入原生列表的数量、字符串、页索引和选择接口。应用接管后，云笺 HWND 保持隐藏。
- 原文动作由当前 Host、context、会话、epoch、revision 和词典身份约束，复用同步写锁与已有提交三态。拒绝写锁或写入前失败时不提交。写入状态为 `Unknown` 时保持隔离，无后续自动写入。界面关闭后，外部 COM 强引用的回调失效。
- 同一修订的布局刷新保留应用显式选择，修订变化后旧选择失效。鼠标命中与绘制共用行几何。显示云笺候选窗口时，根据文档窗口的 DPI 调整候选尺寸，根据输入位置所在显示器的工作区限制位置。锚点下方空间不足时优先翻到上方。
- `adapters/windows/session.rs` 允许应用自绘路径在 `TS_E_NOLAYOUT` 时更新列表。云笺自绘路径等待有效锚点，包括宿主以成功状态返回全零矩形的情形。窗口定位继续使用不激活标志。新增 `Win32_UI_HiDpi` 绑定 feature，Cargo 依赖版本保持现有锁定值。

平台行为依据 [BeginUIElement](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfuielementmgr-beginuielement)、[GetTextExt](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfcontextview-gettextext) 和 [GetDpiForWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdpiforwindow)。DPI 数值受宿主窗口的 DPI 意识影响，跨显示器不同缩放与宿主坐标转换仍需要真实应用验证。

## 本机故障重放

原始 stdout、stderr、返回码、命令、SHA-256 和测试源码身份记录在本机 `.local/round21-runs/<记录名>/`。故障用于验证修复前的行为，最终精确提交和原始工件身份由本轮交付回执单独绑定。

| 本机记录名 | 返回码 | 观测 |
| --- | ---: | --- |
| `round39-tsf-app-drawn-red-count` | 101 | 真实 COM 方法返回 16 条，期望第 17 条为原文操作。旧元素在关闭后仍能查询 |
| `round39-tsf-com-refresh-red` | 101 | 应用选择索引 1，重新发布同一修订后读到 0 |
| `round39-tsf-com-refresh-green` | 0 | 三个应用代绘提交测试通过，其中包含同一修订刷新后提交原所选候选 |
| `round39-tsf-zero-layout-red` | 101 | 模拟宿主成功返回全零矩形，旧路径尝试创建窗口并报错 |
| `round39-tsf-zero-layout-green` | 0 | 专项 Rust 测试 8 项通过，覆盖零矩形等候、界面关闭后回调、同帧重绘、空候选时的显式原文、写前拒绝和写后未知 |
| `round39-tsf-windows-final-lane` | 0 | Windows 输入法库全套 154 项通过，7 项按现有属性跳过 |
| `round39-tsf-windows-clippy` | 0 | Windows 输入法全目标 Clippy 通过，启用 `-D warnings` |

回归命令为 `cargo test -p cloudleaf-windows-ime --lib --locked --offline`。专项回归增加 `-- round39_ --nocapture`。用例驱动生产 COM 方法、模拟文档写入、隐藏 Win32 HWND 消息和布局计算。未进行真实应用窗口操作、TSF 注册或激活。

## 剩余范围

- 云笺自绘候选的独立长释义区域、候选来源及状态展示、自绘的 UI Automation／MSAA 候选提供者尚未实现。
- DPI 跨显示器实机跟随、应用代绘行为、键鼠和读屏需要隔离环境中的真实应用矩阵。
- 系统 TSF 文档中的原生翻译交互仍需接入及测试。独立面板、隔离输入宿主的工程证据由本轮其他报告记录。

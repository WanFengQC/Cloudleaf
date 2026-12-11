# Round 43B 三平台真实桌面验收准备清单

- 当前状态：**`not-run/user-paused`**（等待用户批准隔离测试环境、系统快照及回滚授权；Round 43A 未执行任何真实系统安装、TSF 注册、输入法激活或默认输入法修改）。
- 放行状态：**CL-010 继续关闭**；三平台发行 ZIP 均处于 **`unsigned`** 演练状态。

## 1. 待验三平台精确发行包（提交 `dd9abf477914b8098f9ebeb9fd85fa8208dcaaf3`）

- Windows (`windows-tsf`, x86_64)：`cloudleaf-r43a.189-windows-tsf-x86_64.zip`（SHA-256 `584e74f37957586872bbc85d6da1146503e6113f41ec09898c58cef39f05a1c4`）
- Linux (`linux-fcitx5`, x86_64)：`cloudleaf-r43a.11-linux-fcitx5-x86_64.zip`（SHA-256 `4b16927d24c9b22dda340c909ec74bfa320d2d129028bf1569a3ceb69b2d0f96`）
- macOS (`macos-inputmethodkit`, arm64)：`cloudleaf-r43a.11-macos-inputmethodkit-arm64.zip`（SHA-256 `d51d91ba41ed3d84f68e95cc6a5099c0d9d38c24592195ad4a9c0121668fb0a8`）

## 2. 进入 Round 43B 的前置条件（类别 B 外部授权）

| 平台 / 领域 | 所需外部条件 | 必须验证的真机场景 |
| --- | --- | --- |
| Windows | 隔离 Windows 虚拟机/测试机快照、管理员注册与回滚授权 | 记事本、Edge/Chrome、Word 类办公软件、Electron 编辑器、多行编辑器；组合文本虚线下划线（`ITfDisplayAttributeProvider`）、中/英切换、全拼/简拼/双拼、候选定位/DPI/多屏、MSAA 读屏、用户词典、双向翻译与 `Applied`/`NotApplied`/`Unknown`、注册/卸载逆序清理 |
| Linux | 真实 GNOME 46 Wayland、KDE Plasma Wayland、Sway 与 X11 桌面环境 | Fcitx5 5.1.7 在 GTK/Qt/浏览器中的输入、跨应用焦点切换不退回 64 条原型词典、每窗口中英文模式保持、GTK4 设置中心、Secret Service、X11/Wayland 剪贴板及 **GNOME 46 无 Data Control 时通过 GTK4 预览窗口手动点击复制** |
| macOS | 真实 macOS 15 设备与测试账号授权 | TextEdit、Notes、Safari、Chrome 中的 IMK 生命周期、选区上直接中文起拼覆写、多屏/副屏（含负坐标）/Retina 候选窗口跟随、AppKit 设置中心、Keychain、选区翻译单次替换（保持 `Unknown` 且无自动重试/学习） |
| 正式发行与签名 | Windows Authenticode 证书、Linux 清单签名密钥、Apple Developer ID & Notarization | 正式签名与离线验签替换 `unsigned` |
| 正式质量与数据 | 229 条读音人工审核、独立人工 Gold/双审仲裁/Heldout、正式词频与语义授权、离线模型分发许可 | 产生产出真实 Top-1/Top-5/MRR 与独立翻译质量报告 |
| 长期稳定性 | 获批隔离环境连续运行时窗 | 8 小时稳定性与 24 小时长期运行（多宿主内存/句柄/fsync/Worker 恢复/休眠唤醒） |

## 3. 回滚与安全约束

- 每台测试机在安装前须创建系统快照或独立测试用户目录；
- 出现阻塞或异常时，按 `tools.release_stage` 卸载与逆序注销步骤恢复系统至安装前状态；
- 任何未在真实桌面执行的项在 Round 43B 报告中必须继续标记 `not-run` 或 `blocked`，严禁以受控回放替代实机验收。

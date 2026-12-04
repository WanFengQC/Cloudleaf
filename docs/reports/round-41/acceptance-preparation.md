# Round 41 安装演练与真实环境验收准备

## 发行演练设计

Round 40 的通用清单封装内容、许可和词典范围。它允许只有 CLI 的包进临时安装根，也无法表达同一次升级的目标平台。Round 41 沿用现有原子发布指针、回退、用户迁移、普通文件校验和只限临时目录的约束。显式选择平台时创建版本 2 清单，绑定平台、架构及文件。已有版本 1 清单保持原可读、可回退和不改写，平台包只能用同平台工件升级。具备 Windows 必需组件的旧版清单可升级到 Windows 平台清单。

| 目标 | 必须的本机部件 | 运行环境及交互 |
| --- | --- | --- |
| Windows x64 | TSF DLL、IME 工具、原生面板兼设置入口、Worker | Broker 与面板使用同一可执行文件。DLL、面板和 Worker 必须来自同一提交，保持同目录 |
| Ubuntu 24.04 x64 Fcitx5 | Fcitx5 ELF 插件、addon 描述、inputmethod 描述及框架版权文件 | 系统已有 Fcitx5 5.1.7 系列及动态链接依赖。选择输入法及其桌面交互待单独验收 |
| macOS 15 ARM64 InputMethodKit | Cloudleaf.app 的 Mach-O 可执行文件及匹配的 Info.plist | 构建基线为 Xcode 16.4 和 macOS SDK 15.5。签名及系统是否允许载入待授权验证 |

三平台均验证项目许可证、第三方许可说明、Cargo 锁、词典目录和固定来源锁。生产词典可由通过授权来源清单的基础包提供，或由用户从外部配置明确选择。预检显示包内或外部基础资源和独立翻译组件缺口。Linux 插件及 macOS App 与翻译后台和 Worker 按同目录配对验证。macOS 主程序保持 unsigned，ARM64 Rust 后台保留用于运行的链接器 ad-hoc 签名。研究补充层、外部模型权重、密钥与用户资料不随默认工件分发。Worker 存在仅说明组件齐备性，实际调用能力以方向代码和回放为准。

演练通过 python -m tools.release_stage 对临时目录运行 seal --platform、init、preflight、install、status、rollback、migrate-user 和 uninstall。验证安装前无写入、不同平台拒绝、损坏候选拒绝、活动版本损坏后恢复旧版本、已存在目标用户资料保护。版本 2 工件仍为 unsigned。

## 真实环境授权表

每个环境另记录操作人与授权范围、系统及框架版本、架构和快照 ID、实际回滚验证，批准前保持 not-run/user-paused。绑定 Git SHA、工件 ZIP 和清单 SHA-256、实际二进制 SHA-256、配置及词典 SHA-256。记录系统安装路径与用户目录备份方式。仅使用自行编写的测试文字。验收过程中出现跨文档写入、重复上屏、丢字、密码输入被接管、未授权网络发送、崩溃、资源超限或回退不可验证时，立即停止，记录原始证据并执行经验证的回滚。

| 平台 | 待授权操作 | 真实应用矩阵 | 回滚与证据 |
| --- | --- | --- | --- |
| Windows | 在可还原 Windows 11 x64 测试账户部署绑定 SHA 的组件。先在仓库的注册实现审查当前用户范围、DLL 路径和架构，再由获批操作者按隔离方案注册并启用 | 记事本、浏览器输入框及多行编辑器、Office 类应用、Electron 编辑器、不同完整性等级、密码文本框、不同 DPI 与读屏。逐项覆盖方案切换、标点、候选、翻译确认、取消、Unknown、用户词条和配置热更新 | 先切回已有输入源并关闭测试应用，核查当前测试账户的 Cloudleaf 注册身份再撤销，通过 VM 快照恢复。保留用户设置和用户词库，核对进程与 DLL 释放 |
| Linux | 在 Ubuntu 24.04 x64 桌面会话核对 ldd -r、配置与数据根。在隔离账户按发行版的 Fcitx5 模块及描述目录放置已核验文件，再在 Fcitx5 选择 Cloudleaf | GTK、Qt 和浏览器，覆盖 X11 及 Wayland 适用前端、候选选择、分页、组合、密码、应用间切换、用户词条与翻译能力观察 | 先切回原输入源并退出框架，再撤销本次插件和两个描述文件的变更，恢复原目录和快照。保留 XDG_CONFIG_HOME/cloudleaf 与 XDG_DATA_HOME/cloudleaf 用户资料 |
| macOS | 在 macOS 15 ARM64 隔离账户确认签名、准入策略和系统目录后，按用户级输入法安装路径放置 App，使用系统输入源界面选择 Cloudleaf | TextEdit、Safari 网页编辑器、原生 AppKit 表单、多客户端切换、Unicode 标记文本、Secure Input、VoiceOver 与方向相关的原生翻译能力 | 切回已有输入源并退出有关程序，撤销这次 App 文件与输入源变更，恢复快照。保留 ~/Library/Application Support/Cloudleaf 用户资料 |

每例证据记录环境 ID、应用及版本、精确工件和资源、输入、预期状态、实际结果、开始及结束时间、日志与屏幕证据路径。框架方法返回但缺少文档回执时，记录 Unknown，不把调用正常返回记作 Applied。

### Windows 现场步骤

1. 在批准的虚拟机与专用账户保存 VM 快照，核验一次实际回滚。记录活动输入源、Windows 构建号、体系结构和各应用版本。备份 Cloudleaf 的用户目录；其中输入设置和翻译设置使用 %LOCALAPPDATA%/Cloudleaf/TranslationPanel，用户词库在同一 Cloudleaf 根下独立保存。密钥仍由系统凭据存储管理。
2. 在临时目录对拟部署工件完成安装预检并保存回执。核对 DLL、面板、Worker 同目录。运行 cloudleaf-ime status，若已有同 GUID 的服务或原场景无法还原，停止。受控注册使用 cloudleaf-ime register 加 DLL 的绝对路径。该实现使用当前用户 COM 注册并添加语言 profile。
3. 在批准范围内执行 cloudleaf-ime activate-session 加尚不存在的绝对会话快照路径，验证活动输入源之后逐项运行上表。拍照或导出记录前清除无关应用和真实数据。普通输入、敏感输入以及两方向翻译应使用不同测试文本，逐份保留原文和目标只被写入一次的证据。
4. 先执行 cloudleaf-ime restore-session 加先前的绝对会话快照路径，确认原输入源已恢复，再运行 cloudleaf-ime unregister 和 cloudleaf-ime status 验证撤销。使用相同的测试账户，保留用户资料和失效事务日志。任一步失败时依赖已核验的 VM 快照回退。

Linux 和 macOS 由获批操作者先记录实际框架、前端与配置/数据根，通过原生系统设置启停输入源，再重复上表使用独立证据 ID。系统安装目录由目标发行版或系统验证确认。Mac 试验工件的 unsigned 状态不能给出系统可加载结论。

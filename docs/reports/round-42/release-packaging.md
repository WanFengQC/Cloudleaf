# Round 42 独立工件与依赖预检

Round 41 的 macOS 临时包从 Ubuntu 集成 ZIP 获取许可证和来源元数据，实际二进制从同一提交的 ARM64 原生 ZIP 获取。已核对 Round 41 macOS 清单中的四份 bin 路径仅含 App 的 Info.plist、IMK 主程序及两份同目录助手。该轮词库来自本机缓存，macOS 包本身不构成独立下载物。

Round 42 由各目标 SDK 的作业分别构造 schema 3 工件。每份 ZIP 包含相同构建的原生部件、目标架构、组件 SHA-256、项目和数据许可、来源锁和从固定原件重建的批准基础词库。Windows 使用 TSF DLL、CLI 注册工具、面板与 Worker，Linux 使用 Fcitx 插件、描述文件、设置 GUI、剪贴板助手、Broker 和 Worker，macOS 使用 ARM64 IMK App 加同目录三个助手。目标组件完整性由封包工具校验。外部模型、用户词库和凭据各自保存在已有运行时路径。

预检按现有宿主管理根验证清单、装包架构、活动版本及平台迁移边界。外来平台的本机依赖探测返回未执行。Linux 能识别 GTK4、json-glib、Fcitx5、libsecret、会话总线服务、X11 和 Wayland 库及会话环境。发现会话或系统框架仍需按各平台实测其可用状态。macOS 报告 InputMethodKit、AppKit 和 Security 框架，Apple 签名及首选钥匙串的实际权限另由 SDK 和隔离凭据回放记录。

独立 ZIP 校验、重新解包、安装、升级、损坏拒绝、回滚、用户设置及词库迁移和卸载只在临时目录进行。v1/v2 旧清单保持可读。新工件保持未发行签名状态。交付标准还包括最终 SHA 的 ZIP 哈希、CRC、清单、原始编译和测试记录。

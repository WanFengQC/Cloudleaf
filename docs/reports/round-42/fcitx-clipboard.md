# Round 42 Fcitx5 系统剪贴板

Fcitx5 工具菜单只复制当前可见任务的结果，同时复核焦点、原文、选区、任务和隐私状态。复制不改写应用文档。独立助手从私有标准输入接受最多 64 KiB 的有效 UTF-8，拒绝 NUL。父进程管理交付期限和当前所有者。实际所有权仍由对应窗口系统处理。

X11 使用 libX11 的 CLIPBOARD 选择，Wayland 支持 compositor 提供的 ext-data-control 或 wlr-data-control。两类实际所有者实现不写翻译临时文件。Wayland compositor 未提供受支持协议时返回错误。发行记录协议文件摘要和授权声明。受控环境的 xclip／wl-paste 用于验证，生产路径不调用它们。

本机隔离 Alpine WSL 用户环境的假助手、Xvfb 和无头 Sway 专项均通过。X11 和 Wayland 分别对五份 Unicode、英文、中文、多行和长文本夹具完成逐字节读回。此记录覆盖实际协议，没有注册输入法或使用用户桌面。SDK 回放、安装工件与现场验收状态分别见证据索引。

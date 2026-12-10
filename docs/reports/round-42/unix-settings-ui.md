# Round 42 Unix 图形设置

Linux 由 Fcitx5 菜单启动 GTK4 设置程序，macOS 由 IMK 菜单启动同包的 AppKit 设置程序。两个程序以私有、有界、版本化管道调用同目录面板程序的设置模式。输入选项、用户词条、资源、提供者与释义操作由既有 Rust 控制器执行。Linux 使用 XDG 设置和数据目录，macOS 使用 Application Support。密钥数据单独通过私有管道传入，保存后清空控件，状态回传只有类别。

设置页可编辑拼音方案、候选容量、模糊音、纠错、混排、标点与注释。快捷键使用 Ctrl+Alt+Shift 对应当前活动配置，已有其他修饰键或无法发起任务时透传。启用研究选项不改变其正式准入。设置回执包括磁盘和活动配置版本、组合或提交期间的等待、活动资源身份和宿主进程，后台更新。

用户词典使用原有 UserAction 及 generation 约束，支持搜索分页、增删改、启停、导入导出、备份及恢复，学习开关与清除通过同一存储。破坏性按钮需要再次确认。较早代次的界面会得到冲突并重新读取。本机不存在可信 Applied 的平台仍不能凭框架调用自动学习。

专项入口为 `cargo test -p cloudleaf-translation-panel --test unix_settings --locked --offline`。GTK4 与 AppKit 另分别运行 `cloudleaf-settings-ui --smoke`，并由精确 CI 记录结果。用户真实桌面、焦点、文件选择器及辅助功能保持待验。

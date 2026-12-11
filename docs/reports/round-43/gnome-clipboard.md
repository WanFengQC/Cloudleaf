# Linux GNOME 46 剪贴板安全回退与 Fcitx5 模式持久化报告

## 1. 保留原有直接复制路径

Round 42 既有的 X11 `CLIPBOARD` 与 Wayland `ext-data-control-v1` / `wlr-data-control-v1` 直接复制路径及 `cloudleaf-clipboard-owner` 全部原样保留，5 组协议/宿主机回放（`fake`、`x11`、`wayland`、`fcitx-host`）继续全部通过。

## 2. GNOME 46 Wayland 无 Data Control 协议时的 GTK4 预览回退

在不新增独立发行二进制（保持 release manifest schema 3 不变）的前提下，复用现有 `bin/cloudleaf-settings-ui --clipboard-preview` 实现安全备用复制路径：

- **私有有界二进制 IPC 协议**（`adapters/settings-ui/clipboard_preview_protocol.h`）：
  - Fcitx5 经由私有 `socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC)` 将验证后的译文传入子进程 `STDIN_FILENO`，不经由命令行参数、环境变量、Shell 拼接或临时文件传递任何正文。
  - 帧格式：`[u32 BE total_len][u32 BE version=1][u64 BE task_id][u32 BE text_len][UTF-8 bytes]`，严格限制 `1 <= text_len <= 65536`、禁止内嵌 `NUL`、强制校验合法 UTF-8 与 `task_id > 0`；非法帧以退出码 `3` 拒绝且不打开窗口。
- **用户显式交互与安全边界**（`adapters/settings-ui/linux.c`）：
  - 打开窗口后仅在只读 `GtkTextView` 中展示该份已验证译文；**绝不自动复制、绝不自动粘贴、绝不读取用户原有剪贴板**。
  - 仅在用户显式点击「复制译文」按钮后，通过当前焦点窗口调用标准 `gdk_clipboard_set_text(gtk_widget_get_clipboard(window), text)` 写入系统剪贴板，并在界面诚实反馈状态。
- **单实例、失焦存活与缺程序降级**（`adapters/linux/cloudleaf.cpp`）：
  - 仅在 Fcitx5 验证当前 `task.id`、选区归属与非敏感上下文后，当 `clipboard_.poll()` 返回 `Result::NoProtocol` 时触发回退。
  - 重复点击复制时先关闭旧预览进程再打开新窗口，防止无限堆积预览窗；Fcitx5 失焦时保留已验证的预览快照供用户复制，同时彻底清理 Fcitx5 自身的输入事务（预览窗不持有原文档句柄）；引擎析构时回收预览子进程避免孤儿进程。
  - 若 `cloudleaf-settings-ui` 缺失或启动失败，诚实显示降级提示（引导手动复制），绝不伪造后台复制成功。

## 3. Fcitx5 按输入上下文持久化中英文模式

修复 `adapters/linux/cloudleaf.cpp` 在 `activateContext` 中无条件将模式重置为中文的问题：在 `ContextState` 中保存 `englishMode`，在切换模式、按键处理与失焦清理前同步当前会话模式，重新获焦重建会话时恢复该上下文已选模式，同时保持不同窗口/上下文的模式彼此独立。

## 4. 隔离环境验证证据（Ubuntu 24.04 CI `48696768460`）

| 专项回放 | 验证内容 | 结果 |
| --- | --- | --- |
| `fake` / `x11` / `wayland` / `fcitx-host` | 既有 Round 42 X11/Wayland 直接复制、64 KiB、非法输入拒绝、陈旧选区与敏感上下文保护 | **全部通过** |
| `gtk4-preview` | Xvfb 中预置剪贴板哨兵证明生产 `--clipboard-preview` 零自动复制；7 项非法帧（空/错版本/零任务/NUL/非法 UTF-8/超 64 KiB/截断）全部退出码 3 拒绝；5 组样本（中文、英文、Emoji+多行、空白、64 KiB 边界）经真实 GTK4 `gdk_clipboard_set_text` 写入后由 `xclip` 逐字节读回一致 | **通过** |
| `fcitx-no-protocol` | 模拟无 Data Control 合成器（owner 返回 `'U'`），验证 Fcitx5 诚实提示不伪造成功、私有 socket 帧格式与干净 argv/env、单实例替换旧预览窗、失焦后预览窗存活、删除 `cloudleaf-settings-ui` 后诚实显示缺失降级提示、引擎退出无孤儿进程 | **通过** |
| `cloudleaf-fcitx-replay` | 生产快照跨上下文继承 + 失焦/重新获焦保持英文模式且不污染另一中文上下文 | **通过** |

> **验收边界**：本轮仅在隔离 Xvfb 与模拟 NoProtocol 环境下完成验证；**真实 GNOME 46 Wayland、KDE Plasma Wayland、Sway 桌面交互与复制验收仍为 `not-run`**，留待 Round 43B 实机执行。

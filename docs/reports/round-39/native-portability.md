# Round 39 跨平台边界

## 已实现

`cloudleaf-types` 新增宿主 UTF-16 code unit 到 Rust UTF-8 字节偏移的严格逆向转换，平台入口收到选区位置时可复用。测试覆盖 ASCII、BMP、代理对、组合附加符号、空串、越界和往返。核心帧仍只有组合光标，原生选择区的归属与转换由宿主管理。事件、候选 ID、修订、原文和三态提交沿用现有共享类型。Windows 构建以及 Linux headless 工件只证明共享代码的对应构建。

## Fcitx5 和 InputMethodKit

- Fcitx5 的候选、焦点和组合绑定各自的 input context。其 `commitString` 返回 void，接入时不能据此证明文档写入成功。需要区分框架提交与有证据的客户端结果。上下文销毁必须废弃该上下文的任务。使用框架原生插件与候选接口，不在 C++ 重写搜索与排序。[Fcitx5 5.1.11 InputContext](https://github.com/fcitx/fcitx5/blob/5.1.11/src/lib/fcitx/inputcontext.h) · [Fcitx 插件开发说明](https://fcitx-im.org/wiki/Develop_an_simple_input_method)
- macOS 的 InputMethodKit 方向为每个 IMKInputController 会话绑定一个 Rust 输入实例，按原生标记文本范围和选择区转换 UTF-16 偏移。取消动作应核对恢复原文和实际文档写入的边界。[InputMethodKit](https://developer.apple.com/documentation/inputmethodkit) · [IMKInputController 取消组合](https://developer.apple.com/documentation/inputmethodkit/imkinputcontroller/cancelcomposition%28%29?changes=_9)

本机可用 Rust 目标只有 `x86_64-pc-windows-msvc`。通过 `Get-Command` 检查 Xcode、Swift、Clang、pkg-config、Fcitx5 和 CMake；通过 `wsl --list --verbose` 与 `docker info` 检查可用 Linux 环境。未找到 Apple SDK 或可运行的 Fcitx5 构建宿主。Windows 上有 WSL 和 Docker 客户端，只有停止的 Docker WSL 发行版，Docker Linux 守护进程未运行。Linux 和 macOS 的原生源码、原生编译、注册及应用验收均未完成。IBus 仍保留为兼容方向。

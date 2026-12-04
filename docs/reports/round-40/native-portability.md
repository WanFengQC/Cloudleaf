# Round 40 Linux 与 macOS 原生适配

## 使用共享输入核心

`adapters/native-core` 提供两种原生宿主共用的 C ABI。每个输入上下文拥有一个 Rust 会话，候选索引必须匹配帧修订，宿主复制短期文本视图。拼音解析、候选和翻页来自 `cloudleaf-input`。本轮使用已有内嵌原型数据。生产词库、学习、翻译与热设置尚未接入这两个宿主。原生框架的文本提交接口没有客户端成功回执，事务以 Unknown 退休，只向原目标发出一次，不触发学习或重放。

## Linux Fcitx5

`adapters/linux/cloudleaf.cpp` 实现实际 `InputMethodEngineV2` 和 `AddonFactory`，以 `InputContextProperty` 持有会话。接收原生按键、区分接管与透传、发布客户端组合和候选，处理选词、分页、取消、失焦与上下文退出。外部候选对象失效后不目标切换或提交。密码及敏感上下文不接管。插件名、addon 和 input method 描述使用同一标识，CMake 动态链接 Ubuntu SDK 提供的 `Fcitx5::Core`，其导入目标传递 Config 和 Utils。Rust 静态库使用 Threads、`dl`、`m`、`rt`、`util`，链接阶段要求无未定义符号，CI 再检查工厂导出和动态依赖。

Windows 本机用 Linux 目标 LLVM 22.1.3 针对 Ubuntu 24.04 的真实 Fcitx5 5.1.7-1build3 SDK 编译检查 C++，启用 `-Wall -Wextra -Werror`，返回码 0。SDK 仅下载官方开发包并隔离解包，未启动 Linux 桌面或安装输入法。相同 Linux SDK 由明确分支的 `ubuntu-24.04` job 链接真实 ELF 工件。IBus 保留兼容方向。[Ubuntu 开发包](https://packages.ubuntu.com/noble/libfcitx5core-dev) · [Fcitx5 插件装载器](https://github.com/fcitx/fcitx5/blob/5.1.7/src/lib/fcitx/addonloader.cpp)

| 固定 Ubuntu 开发包 | SHA-256 |
| --- | --- |
| libfcitx5core-dev 5.1.7-1build3 amd64 | `31688aa12c7ef4f52bbcd526dafffa4d7d3298021b4e9b15d3157e55d89c556a` |
| libfcitx5config-dev 5.1.7-1build3 amd64 | `c83b9dcb164915aff840a36d0b59fa1e3c9f2ae6bc26679f3c218149096c81b1` |
| libfcitx5utils-dev 5.1.7-1build3 amd64 | `d7e37b7632a1b0b0f17856789b030571e674c93fe44a159b8bec7eebc1dfda78` |
| linux-libc-dev 6.8.0-31.31 amd64 | `21c631ba4da3d38d92a133e28a8a14278e1e00174ed135a20661d1e532e05ca5` |

Ubuntu 原始版权文件声明 Fcitx5 主体为 LGPL-2.1-or-later，另列 LGPL-2-or-later、Expat 等子项。CI 工件提供实际开发包版权文件和云笺自身 MIT 许可。当前工件用于验证，不包括 Fcitx5 框架动态库或研究数据。

## macOS InputMethodKit

`adapters/macos/main.m` 为实际 `IMKInputController`，建设标记文本、UTF-16 选区、可点击的原生不激活候选面板、生命周期与按键派发。候选控件含源帧修订，活跃客户端每次检查标记文本归属。已变化的标记文本不覆盖。安全输入和不受支持的宿主接口透传。系统 `insertText:replacementRange:` 写入不向 Rust 伪造 Applied。工程包含 `Info.plist` 和可构建的 App 目录结构。

本机没有 Apple SDK，专门 push workflow 使用 GitHub 标准 `macos-15` runner、Xcode 16.4 和 macOS SDK 15.5，链接 AppKit、Carbon、InputMethodKit、Security 并记录二进制 UUID、动态库和签名检查。最终原生链接及工件身份以同一最终提交的独立 workflow 和本机交付回执为准。原生键盘、读屏、真实应用及签名发行待验。[Apple InputMethodKit](https://developer.apple.com/documentation/inputmethodkit) · [GitHub macOS 15 镜像](https://github.com/actions/runner-images/blob/main/images/macos/macos-15-arm64-Readme.md)

## 本机验证与边界

- Rust 原生会话测试 2 项通过，覆盖两会话隔离、拼音候选真实共享核心、一次 Unknown 退休、旧候选拒绝和取消。保留首次测试只读方法名编译失败及修复后输出。
- Linux SDK 校验保留 Windows 默认头文件失败、缺少 Ubuntu UAPI 头文件失败及修复后输出。`round40-fcitx-linux-pinned-typecheck` 记录实际命令、C++ 源文件、C ABI 头文件哈希，返回码 0。此项为 SDK 类型检查。
- 本机完整 SDK、测试命令、原始文件和脚本身份见 `.local/round40-native-platform-evidence.json`。独立原生 CI 与 Windows/Linux Core CI 分开上传和核验工件。Fcitx5 或 macOS 系统安装、注册及实际宿主交互未执行。

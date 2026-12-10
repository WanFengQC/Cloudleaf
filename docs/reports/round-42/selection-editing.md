# Round 42 三平台选区编辑与写入回执

| 平台 | 选区读取 | 原子替换与客户端回执 | 产品操作 |
| --- | --- | --- | --- |
| Windows TSF | 通过生产 COM 文档和编辑会话读取 | 原会话、选区与回写许可复核，按实际回执区分 Applied、NotApplied、Unknown | 显式确认写回 |
| Linux Fcitx5 | 支持 SurroundingText 的前端可读取并核对文本及位置 | 5.1.7 的删除与提交为分别调用，缺少文档端确认，部分写入无法排除 | 所选英文仅预览及复制 |
| macOS IMK | 当前客户端允许时读取 UTF-16 范围 | 使用同一客户端显式替换，经复核的框架调用后仍为 Unknown | 预览、复制、显式单次交付 |

本轮核对了 Fcitx5 5.1.7 SDK 声明及受控 InputContext。GTK、Qt 和浏览器不同前端能否持续更新 SurroundingText，仍应在获批的 X11 和 Wayland 桌面逐个测试。当前保留原文，避免用删除加提交合成替换。IMK 的受控客户端检验了事务和范围，真实应用写入结果仍由现场验证提供。 [Fcitx5 5.1.7 接口](https://github.com/fcitx/fcitx5/blob/5.1.7/src/lib/fcitx/inputcontext.h) · [Apple InputMethodKit](https://developer.apple.com/documentation/inputmethodkit)

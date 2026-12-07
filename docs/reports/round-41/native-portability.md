# Round 41 Linux 与 macOS 原生适配

## 生产会话与目录

Round 40 的两个原生入口直接构造内置原型词典会话。改用生产运行时创建会话，Rust 负责读取和验证产品设置、活动词库、用户词条及代次，保留共享应急快照和诊断。Fcitx5 使用 `$XDG_CONFIG_HOME/cloudleaf` 与 `$XDG_DATA_HOME/cloudleaf`，两者分别默认到 `~/.config/cloudleaf` 和 `~/.local/share/cloudleaf`。InputMethodKit 使用 `~/Library/Application Support/Cloudleaf` 和其中的 `user` 子目录。原生进程复用运行时，每个上下文拥有独立 Rust 会话。配置和资源更新通过原生事件循环推进，空闲时热应用，组合或已准备提交时维持原快照。

Fcitx5 自实际 InputContext 输出预编辑、标注及候选，动作区展示中英文模式。工具菜单提供显式提交拼音原文，保留 Enter 既有候选确认行为。InputMethodKit 从实际客户端复制选区、标记和内容，使用 UTF-16 单位及候选修订，菜单提供模式切换。候选字符串在调用原生框架前全部复制，原生面板只保存本机对象、稳定修订和候选索引。密码、敏感、关闭的 Fcitx5 上下文，以及启用安全键盘事件的 InputMethodKit 客户端均停止接管。

## 交付和恢复

每次激活及焦点失效绑定本进程内唯一文档身份和焦点代次。准备的提交必须复制结果、检查原目标，并在调用框架前消费一次交付资格。该阶段能证实目标失效时结果为 NotApplied。Fcitx5 的 `commitString` 和 IMK 的 `insertText:replacementRange:` 交付到客户端，无文档写入回执，交付后归为 Unknown。框架回调可重入，回调结束后需核对原会话状态才能更新界面。Unknown 事务不自动重放也不持久学习，手工用户词条走共享运行时。IMK 明确请求结束组合时，仅在原标记可核验且安全键盘事件未启用的情况下送出拼音原文。取消和外部已改变的标记保留独立边界。 [Fcitx5 5.1.7 InputContext](https://github.com/fcitx/fcitx5/blob/5.1.7/src/lib/fcitx/inputcontext.h) · [Apple IMKInputController](https://developer.apple.com/documentation/inputmethodkit/imkinputcontroller)

## 验证门禁

继续构建原生 Fcitx5 ELF 插件和 InputMethodKit App，工件原有路径兼容。原生 SDK 回放由真实 Fcitx5 InputContext 和 AppKit 类型验证。macOS 的 IMK 服务由真实框架创建，受控客户端直接驱动 IMKInputController 所使用的生产文档会话。首轮 SDK 拒绝用受控客户端初始化系统控制器，原记录保留。回放检查候选、组合、敏感透传、失效和文档交付次数。真实桌面、系统激活和文档写入回执另行验收。原生 SDK 构建、受控回放及实际规模资源验证按实际执行记录。

## 翻译与释义

从原生菜单明确发起当前候选翻译、选中英文翻译、候选释义和已选词语释义，消费共享 Rust 任务、私有 Broker、Worker 和语义查询。原生宿主只读取明确选区，过滤卸载、敏感、焦点和编辑变化后的结果。

Fcitx5 只对当前候选提供确认交付。Fcitx5 SurroundingText 可以读取当前选区，删除与提交是分离调用，因此英文选区翻译只提供预览，原文保留。Fcitx5 剪贴板扩展的同名接口记录剪贴板历史，系统复制另待可验证的原生接口。InputMethodKit 以原选区两端、文本、客户端、焦点和会话代次校验回写，在 AppKit 原生预览提供显式复制和确认。所有有写入的交付继续使用原有三态。

## 构建和本机证据

- 固定 CC-CEDICT 与 Unihan 原件经过现有构建流程，分别生成 123,544 与 44,431 条投影。与前轮一致，运行时 SHA-256 分别为 `03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431` 与 `1b13b199440c0ca9b59074de9100f58c6a0b847b12a7b986e1b752084ff60f8e`。构建原始记录为 `.local/round21-runs/round41-unix-cedict-rebuild/` 及 `.local/round21-runs/round41-unix-unihan-rebuild/`。
- 本机 Ubuntu 24.04 Fcitx5 5.1.7 SDK 对插件和框架回放通过严格类型检查。首次缺少 EventLoop 定义的编译日志保留为 `.local/round21-runs/round41-fcitx-early-typecheck/`。最新源码校验、真实 ELF 和 App 链接、SDK 回放及两份独立工件以最终交付回执为准。
- CI 两平台重建核验固定资源，在隔离配置中连接 CC-CEDICT。原生回放断言相同活动资源摘要已通过实际菜单或状态动作发布。工件不包含原件、词典或模型权重。独立 Rust 大资源回放另外验证 Unihan 目标损坏后保留旧资源，以及新宿主加载旧资源。
- 两平台原生包内包含配对的 Broker 程序与 Worker。macOS App 主程序未签名，ARM64 辅助程序保留系统链接器本机执行所需的 ad-hoc 签名。签名发行、真实桌面、语言质量、离线模型分发及本机普通应用交互仍待验收。

# Round 34 候选集成与事务

实现 `939e62a66c404d03cd2da7c8b24d12123818cfe4`，基线 `111ac4f0a9dd06736ca28e3e60141e7b7ad4b457`。[设计](../integration-round34-design.md)

## 实际输入链路

同一 `InputEngine` 运行普通 lexical、上下文保首选、上下文条件提首选、纠错救援以及组合试验。Windows 隔离入口只公开两个经过固定数据宿主事务验证的上下文策略。额外模型在会话创建前校验 SHA、词典绑定和内存容量，由互相隔离的执行及投影引擎共用一次模型内存。研究开关只存在于明确的启动参数和 Rust 接口。在正常资源重装时返回普通策略，旧帧修订失效。

```powershell
cloudleaf-ime --interactive-input-host RUNTIME SHA LEXICAL SHA --experimental-candidates context CHARACTER SHA
cloudleaf-ime --interactive-input-host RUNTIME SHA LEXICAL SHA --experimental-candidates context-promoted CHARACTER SHA
```

候选依次携带实际 entry ID、归一位置、原始字节、解释弧及正文；混排尾部标点保留原位置。多源同文以普通路径作为代表，记录其他来源。救援的局部边序号止于生成图，入帧时绑定实际稳定边。选词、确认、翻页与学习控制继续经过原有事务。显式实验期间，包括普通路径代表在内，不产生持久学习凭据。关闭实验后恢复普通学习资格。

普通通道先使用配置的上限。研究复用剩余额度，字符池共用普通图，救援图从剩余边额度提取。全修订资源上限为 16,384 边、200,000 展开、50,000 路径。字符池、救援和融合各自保留统计，宽度淘汰与合并单列。超限或取消时保持普通候选和显式原文。多段混排及保护字面不运行研究通道。

## Windows 固定数据

固定词典 SHA-256 `03891e9e7540fca778d02fcd5c468825a9c32b96dabb8dac6de54b21b72f1431`，lexical `36dc4d9057bc70e3494fe397da09e8ab6f187c435bd735b66a7734f9d414fce5`，Witten–Bell `516d78a23786470c5ba7c1c7ee45e82c80eaaccd7eb1e3b541faf55d8f93b44b`。

`round34_actual_host_experimental_candidate_transactions` 使用现有 `configured_host` 启动和 `LocalHost::process` 执行。普通帧缺少“门口有一把蓝伞”。上下文保留普通首选正文，研究目标以七条真实词条进入可选帧。测试检查现有提交请求的失败可重试、显式重试成功、未知状态不重放和隔离复位，以及旧帧、错位、迟到与重复回执。方向键、翻页、数字、Enter、Space、显式原文、Escape 均通过既有动作。首次真实回放保存了首选正文相同而 ID 因策略切换改变的断言失败，同一测试随后分别检查正文和新 ID。

冻结开发、历史难例与救援共 33 案，每策略各跑 552 键。五个策略均走实际候选选择及 Applied。普通、保首选、条件首选、救援、组合分别有 13、18、18、15、20 次固定目标实际提交。关闭研究后恢复基线候选序和身份，修订继续前进。归档回放二进制 SHA-256 为 `1ec2c1194a91c9f6de23350865cc6664c48860d295dd9486379dc58c0fbe0b41`。完整回放见 `.local/round34-candidate-integration-final/`。

## 实际救援对照

固定 Release 的 `InputEngine` 重放中，`paio` 的“票”在救援及组合模式第 9，定向模糊 `lali` 的“哪里”第 10。正常 `xiangfa` 的“想法”保留第 1。目标经现有选词请求得到 Applied，实验提交没有学习凭据。长句 `mingzaojidedaifna` 返回带一次交换解释的多词条路径，目标“明早记得带饭”没有进入展示。该长句的目标丢失原因仍为 `undetermined`。原始正文、实际词条路径、选择和确认均在 `.local/round21-runs/round34-early-runtime/`。

## 应用绘制的 TSF 候选

应用可在 `BeginUIElement` 将 `pbShow` 置为 false，从而自己绘制候选。标准 `ITfCandidateListUIElementBehavior` 提供 `SetSelection`、`Finalize`、`Abort`，其中 `Finalize` 提交当前选中候选。独立原文页脚在这个界面的可达性仍待解决，现有 Enter 和宿主快捷键继续沿用。真实桌面为 `not-run/user-paused`。 [BeginUIElement](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfuielementmgr-beginuielement) [CandidateListUIElementBehavior](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nn-msctf-itfcandidatelistuielementbehavior)

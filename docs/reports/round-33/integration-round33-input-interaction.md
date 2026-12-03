# Cloudleaf Round 33 Windows 显式原文提交

在 Windows 隔离输入宿主增加“提交原文”按钮，在 Cloudleaf 自绘 TSF 候选浮层增加原文操作行。它位于候选列表外，不占候选名额。所用路径为 `adapters/windows/candidate.rs`、`isolated_input.rs`、`session.rs`。执行链共用 `InputEngine::confirm_literal`、双引擎预检和原文回执。调用前绑定 Host 会话、epoch、帧修订和活动词典，TSF 写锁内另核对当前 `ITfContext`，隔离窗口核对焦点和目标文档。候选行为仍通过原选词路径，Enter 确认高亮，Ctrl+Enter 等修饰键继续透传。应用自绘候选时遵循原 UIElement 绘制选择，尚未提供原文页脚。

宿主回执区分写入成功、写入前失败和写入结果未知。显式动作保留原始大小写、数字、小数和标点，候选注释、翻译、学习与额外换行均无来源。已失效帧不会跨焦点、上下文、词典或模式提交。Unknown 保持隔离，迟到锁或重复确认均不重放。

新测试覆盖双引擎帧分歧、过期词典、设置延迟与应用、失焦、取消、CN/EN 模式、宿主写入失败与三态。在首次线路验证中，测试夹具使用了超出机械宿主搜索容量的配置，模拟 SetSelection 失败实际上发生在写入后。保留 `.local/round21-runs/r33-targeted`。独立修正后的写前故障从 GetRange 注入，保留写后不确定、同步锁迟到和宿主恢复的完整断言。`.local/round21-runs/r33-windows-literal-green` 留存第二次失败，因为 GetStatus 首先走了只读预判。最终测试使用实际实现的全套运行。

新增字面保护包括版本串、多个小数点、重复连字符、带符号量、含符号的科学计数法、Windows 路径。Round 32 原小数与标记型号规则和旧混排回归保留。复杂格式以字面为先，混排默认关闭。真实窗口路由、可访问性和应用兼容继续 `not-run/user-paused`。

## 固定词典的无窗口验收

精确实现 `12707e3036243198878cd95e33bb255631806edb`，固定 CC-CEDICT 和 lexical。满十项且没有原文行时，独立原文动作提交原按键，普通 Enter 仍提交高亮，候选帧中的第五项保持，其他选词线路由既有回归单独覆盖。真实工作表及边界组合见 `.local/round21-runs/round33-win-literal-fixed`，命令返回 0，输出 SHA-256 `bd94900607154e29f2366c72261f6b632d97a34881288424dbfed23e758b1b6b`。原生无窗口三态和焦点验证见全目标测试原始输出。

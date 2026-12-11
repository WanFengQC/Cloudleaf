# macOS InputMethodKit 候选定位、选区覆写与选区替换报告

## 1. 实查与复现的真实源码缺陷

1. **普通输入选区覆写被阻断（`adapters/macos/main.m` `handleEvent:client:`）**：
   - 先前在无活动组合时遇到 `selection.length != 0` 直接返回 `NO`，导致用户选中正文后键入中文拼音或中文标点时，首字符退回给宿主应用按英文覆写选区。
   - **修复**：改为仅拒绝 `selection.location == NSNotFound`、范围溢出或已有外部未结束组合；先验证并暂存选区锚点，待 `cloudleaf_session_key` 实际消费按键后写入 `_insertionAnchor`，使中文起拼与标点均通过 `setMarkedText` / `insertText` 完整替换原选区。
2. **零宽光标矩形与多屏候选定位缺陷（`adapters/macos/main.m` `showCandidates:client:`）**：
   - 核验 Apple `IMKTextInput` 语义：`attributesForCharacterIndex:lineHeightRectangle:` 返回 Cocoa 全局屏幕坐标 `NSRect`（原点位于主屏左下角，与 `NSPanel setFrameOrigin:` 同系），无需盲目加减固定偏移常量；但多个真实宿主会返回零宽竖线光标矩形（`width == 0, height > 0`），而原代码存在两处真实缺陷：
     - `NSIsEmptyRect(anchor)` 将 `width == 0, height > 0` 判为空，直接放弃更新并遗留陈旧候选窗；
     - `NSIntersectsRect(screen.frame, anchor)` 对零宽矩形返回 `NO`，导致副屏（含负坐标左/下副屏）候选窗被错误回退到主屏。
   - **修复**：抽离纯几何函数 `cloudleafAnchorIsUsable`、`cloudleafSelectScreenVisibleFrame`、`cloudleafPlaceCandidateOrigin`：
     - 接受有效横排零宽光标（`w >= 0 && h > 0`）与竖排光标（`w > 0 && h >= 0`），拒绝 `NSZeroRect`/负尺寸/`NaN`/`Inf` 并在不可用时显式 `orderOut` 隐藏候选窗（绝不跳回主屏左下角 `(0, 0)`）；
     - 组合末尾索引返回空矩形时回退查询首字符索引 `0`；
     - 多屏匹配优先按光标点包含判定，再以 1pt 探针相交，最后按最小欧氏距离选最近屏幕，并将候选窗收敛在目标屏 `visibleFrame` 内（底部自动向上翻转至光标行上方）。
3. **孤立 UTF-16 代理项保护**：在 `startTaskKind:` 与 `confirmTask:` 中校验 `dataUsingEncoding:NSUTF8StringEncoding` 非空，拒绝损坏的半代理对选区进入翻译任务。
4. **`replay.m` 补齐 `attributesForCharacterIndex:lineHeightRectangle:`**：使 macOS CI 首次真实覆盖 `showCandidates:client:` 定位链路。

## 2. 确定性坐标矩阵（10 项，macOS 15 CI 全部通过）

在 5 屏组合（主屏 `[0,0,1440,900]` 含 Dock/菜单栏 `visibleFrame` + 左负 X 副屏 `[-1920,0,1920,1080]` + 右副屏 `[1440,0,1920,1080]` + 上副屏 `[0,900,1440,900]` + 下负 Y 副屏 `[0,-900,1440,900]`）上验证：

1. 主屏零宽竖线光标 `(400, 500, 0, 18)` → 准确落于光标行下方 `(400, 360)`；
2. 左侧负 X 副屏零宽光标 `(-900, 500, 0, 20)` → 停留在左侧副屏 `(-900, 360)`，不回退主屏；
3. 右侧副屏近右缘 `(3300, 500, 0, 20)` → 收敛于右副屏右边界内；
4. 上方副屏 `(500, 1400, 0, 20)` → 落于上方副屏 `(500, 1260)`；
5. 下方负 Y 副屏 `(500, -400, 0, 20)` → 落于下方副屏 `(500, -540)`；
6. 屏幕底部贴近 Dock `(300, 80, 0, 20)` → 向上翻转至行上方 `(300, 100)`；
7. 屏幕顶部贴近菜单栏 `(300, 855, 0, 20)` → 落于行下方且不越出顶部；
8. 滚动容器内光标轻微滚出左副屏外 `(-1950, 400, 0, 20)` → 选最近左副屏边界 `(-1920, 260)`；
9. 竖排/零高光标 `(600, 400, 18, 0)` → 有效定位并收敛；
10. `NSZeroRect`、负宽、NaN → 返回 `placed == NO` 并隐藏候选窗，不跳向 `(0, 0)`。

## 3. 15 项选区替换完整性矩阵（macOS 15 CI 全部通过）

通过 `ReplayClient` 与受控模拟 Broker 覆盖全部 15 项样本（UTF-16 范围精确核对）：

1. ASCII 英文（`Hello world`）
2. 中英混合（`中英 mixed 123`）
3. 中文标点（`你好，世界！`）
4. Emoji（`😀` 前缀 + `🚀🎉` 选区 + `🌟` 后缀）
5. UTF-16 代理对（非 BMP 音乐符号 `U+1D11E`）
6. 组合字符（`cafe\u0301 resume\u0301`）
7. 反向选择规范化 `NSRange`
8. 跨行选择（`line1\nline2`）
9. 多段文本编辑
10. 翻译期间选区原文被外部修改 → 拒绝写入、保持原文
11. 选区内容相同但 UTF-16 位置偏移 → 拒绝写入
12. 翻译期间客户端失焦 → 取消任务、不向旧客户端写入
13. 文档关闭 / 选区变 `NSNotFound` → 取消任务、不写入
14. 翻译结果迟到（失焦重入后返回）→ 不重新显示、不写入
15. 重复点击确认按钮 → 严格仅单次交付

**写入语义与安全结论**：15 项全部维持 `CLOUDLEAF_COMMIT_UNKNOWN`，未复现选区翻译字符丢失或越界；确认无自动重试，且用户目录除 `.writer.guard` 锁文件外未写入任何自动学习数据。

> 真实 macOS 桌面应用（TextEdit、Notes、Safari、Chrome）与 Apple Developer ID / Notarization 验收留待 Round 43B。

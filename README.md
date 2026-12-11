# 云笺 Cloudleaf

云笺（Cloudleaf）是一个以 Rust 为核心、本地运行优先、面向三平台原生系统集成的跨平台中英双语翻译输入法项目。最终产品范围由 [50 项稳定需求](docs/product-scope.md) 与 [v2 路线图](docs/roadmap.md) 约束，不因阶段拆解而缩减。

> **分支与验收状态说明**
> - `main`（`a564fd4`）仍保留 M1/M2 原型基线；当前三平台产品集成与 Round 43A 验收前置修复位于 `codex/integration-round21` 分支，尚未合并进 `main`。
> - 全部三平台发行工件均处于 `unsigned` 状态；真实操作系统桌面应用验收（Windows 记事本/浏览器/办公/Electron、Linux GNOME/KDE/Sway、macOS TextEdit/Notes/Safari/Chrome）为 `not-run/user-paused`；**CL-010 保持关闭**，当前工程验证与受控宿主回放不构成正式产品发行验收。

## 当前工程能力（`codex/integration-round21` / Round 43A）

- **共享 Rust 核心（ABI 2）**：输入状态、多路径全拼/简拼/小鹤双拼、候选生成与去重、提交三态事务（`Applied` / `NotApplied` / `Unknown`）、用户词典与仅限可信 `Applied` 的选择学习、版本化资源代次校验与跨会话 `Arc` 生产快照共享（加载 CC-CEDICT 123,544 条 + Unihan 44,431 条后，新会话与焦点切换直接继承生产快照，不回退 64 条原型词典）。默认搜索保持 `lexical` 与 `Greedy`，研究补充资源与在线翻译默认关闭。
- **Windows 原生适配（TSF / COM / STA）**：`ITfTextInputProcessor`、按键处理、组合文本与 `ITfDisplayAttributeProvider`（支持激活前类工厂查询、`IEnumTfDisplayAttributeInfo` / `ITfDisplayAttributeInfo` 及 `GUID_PROP_ATTRIBUTE` 安全降级）、自绘/应用代绘候选窗、MSAA 可访问性、隔离设置与生产词库、双向翻译面板/离线 Marian Worker 与选区三态确认回写、注册事务与逆序回滚验证。本轮暂不声明 `IMMERSIVESUPPORT` 与 `SYSTRAYSUPPORT`，未执行真实系统 TSF 注册与激活。
- **Linux 原生适配（Fcitx5 / GTK4）**：Fcitx5 5.1.7 插件共享 Rust ABI 2 会话、生产词典与用户词典、按上下文持久化中英文模式、GTK4 设置中心、Secret Service 安全凭据、单次在线授权、X11 `CLIPBOARD` 与 Wayland `ext-data-control-v1` / `wlr-data-control-v1` 直接复制；在缺少 Data Control 协议的 Wayland 合成器（如 GNOME 46）下回退至 `cloudleaf-settings-ui --clipboard-preview` 独立 GTK4 预览窗口（经由私有 `socketpair` 有界帧传文，需用户显式点击复制，不自动复制或改动原文档）。Fcitx5 选区翻译仅预览与复制，不自动删改原文；IBus 兼容仍待后续评估。
- **macOS 原生适配（InputMethodKit / AppKit）**：IMK 控制器共享 Rust ABI 2 会话、生产词典与用户词典、AppKit 设置中心、Keychain 凭据、翻译 Broker 与逐次授权、普通输入覆写选区、支持零宽光标与多屏负坐标的候选窗口定位、选区复核后单次替换交付（无文档回执时严格记为 `Unknown`，不自动重试、不自动学习）。
- **双语词典与独立翻译运行时**：`cloudleaf-translation` / `cloudleaf-offline` / `cloudleaf-translation-panel` / `cloudleaf-translation-worker` 与输入实时路径隔离；在线与本机回环请求均需逐次显式授权，凭据仅存系统安全存储（Windows Credential Manager / Linux Secret Service / macOS Keychain），不落盘配置文件、参数或环境变量。

最近轮次与设计文档见 [Round 档案](docs/reports/README.md)、[Round 42 状态](docs/reports/round-42/status.md)、[Round 43A 设计](docs/reports/round-43/design.md) 与 [50 项产品能力追踪](docs/reports/cloudleaf-product-readiness.md)。

## 环境

- Git。
- [官方 rustup](https://rust-lang.org/tools/install/) 和 Rust **1.90.0**；`rust-toolchain.toml` 锁定工具链，MSRV 同为 1.90.0，edition 2024。
- Windows 使用 `x86_64-pc-windows-msvc`，安装 Visual Studio C++ 构建工具及 Windows SDK；Linux 原生插件需 Fcitx5 5.1.7 / GTK4 / X11 / Wayland 开发包；macOS 原生输入法需 Xcode / macOS 15 SDK。
- Python **3.11+**（CI 固定 3.12），只用于工程审计、数据管线、发行归档与性能报告，输入核心无 Python 运行时依赖。

Windows PowerShell 若尚未识别 Cargo，可在当前终端设置：

```powershell
chcp 65001 > $null
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()
$env:PYTHONUTF8 = "1"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
```

## 构建与验证

```text
rustup toolchain install 1.90.0 --profile minimal --component rustfmt --component clippy
cargo fetch --locked
cargo build --workspace --locked --offline
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --all-targets --locked --offline
cargo test --workspace --doc --locked --offline
cargo build --workspace --release --locked --offline
python scripts/check_workspace.py
cargo install cargo-audit --version 0.22.2 --locked
python scripts/audit_windows_dependencies.py --output .local/input-dependency-audit.json
python scripts/check_offline_vendor.py .
python scripts/audit_translation_dependencies.py --output .local/translation-dependency-audit.json
python scripts/check_report_archive.py
```

工具链首次安装需要下载。所有依赖均通过精确审计政策与 `Cargo.lock` 锁定，首次 `cargo fetch --locked` 后全部离线构建与测试，输入核心不访问网络。Core CI 对 Windows/Ubuntu 执行上述全量检查并打包 Windows 演练 ZIP；Native CI 在 Ubuntu 24.04 与 macOS 15 上分别构建并回放 Fcitx5/GTK4 与 InputMethodKit/AppKit 原生工件。M1/M2 基线记录仍保留于 [基线与 CI 记录](docs/reports/round-01/foundation/cl001-cl002-baseline.md) 和 [历史验收报告](docs/reports/round-01/foundation/m1-m2-validation.md)。

## 运行输入原型与研发宿主

```text
cargo run --locked --offline -p cloudleaf-cli -- --query nihao
cargo run --locked --offline -p cloudleaf-cli -- --replay "nihao <Space> zhongguo <Enter>"
cargo run --locked --offline -p cloudleaf-cli -- --replay "ni <PageDown> 2"
cargo run --locked --offline -p cloudleaf-cli -- --replay "nihao <Left> <Backspace> <Esc>"
cargo run --locked --offline -p cloudleaf-cli -- --replay "nihao <Space> YuN <Raw:@example.org>"
cargo run --locked --offline -p cloudleaf-cli -- --help
```

显式使用固定词典与受控 Windows Host 复核（不注册或激活系统 TSF，也不向真实应用提交文字）：

```text
python scripts/verify_input_lexicon.py --release FIXED_RELEASE --output NEW_RECEIPT.json
cargo run -p cloudleaf-cli --release --locked --offline -- --search-lexicon FIXED_RELEASE/runtime.tsv --search-sha VERIFIED_RUNTIME_SHA --query nihao
cargo run -p cloudleaf-windows-ime --bin cloudleaf-ime --release --locked --offline -- --review-input-host FIXED_RELEASE/runtime.tsv VERIFIED_RUNTIME_SHA
```

无外部生产词典时，内嵌应急词典仅 **64 条手写数据**，用于冷启动回退与原型验证，不代表生产词库规模或语言质量。完整实现约定见 [M1/M2 设计](docs/reports/round-01/foundation/m1-m2-design.md)、[Round 14 设计](docs/reports/round-14/input-round14-design.md) 与 [数据格式](data/README.md)。

## 性能与排序报告

```text
python scripts/benchmark.py --iterations 1000 --output .local/m2-performance.json
cargo test -p cloudleaf-input --test corpus --locked --offline -- --nocapture
python -m unittest discover -s tests -p "test_*.py"
python scripts/evaluate_algorithms.py --output-dir .local/algorithm-v1
```

基准与评估脚本输出原型延迟与研究种子对照，**不得外推为生产词库或真实操作系统输入法端到端性能**。正式语言质量指标（Top-1 / Top-5 / MRR）、独立人工 Gold、双审仲裁、Heldout 保管及现代词频均仍待正式准入。详见 [评估规范](docs/algorithm-evaluation.md)。

## 模块架构

| 模块 / Crate | 职责 |
|---|---|
| `cloudleaf-types` | 平台无关事件、候选帧、稳定错误和三态提交确认协议 |
| `cloudleaf-pinyin` | 有界全拼、简拼、小鹤双拼与模糊音/纠错解析 |
| `cloudleaf-dictionary` | 严格词典校验、SHA-256 身份与内存索引构建 |
| `cloudleaf-search` | 整句搜索词条格、有界路径搜索与研究评分后端 |
| `cloudleaf-candidate` | 确定性排序、去重、注释与有界候选生成 |
| `cloudleaf-user` | 用户词典持久化、代次锁、备份恢复与本地选择学习 |
| `cloudleaf-input` | 输入状态、光标、选择、模式与生命周期状态机 |
| `cloudleaf-settings` | 跨平台输入/资源配置原子存储、回执与后台轮询 |
| `cloudleaf-native-core` | 供 Linux Fcitx5 与 macOS IMK 共享的 Rust ABI 2 生产运行时与跨会话快照 |
| `cloudleaf-windows-ime` | Windows TSF COM 服务、显示属性提供者、候选 UI/MSAA 与受控回放宿主 |
| `cloudleaf-cli` | 命令行测试宿主与独立基准入口 |
| `cloudleaf-translation-ipc` / `cloudleaf-translation-integrity` | 轻量私有管道协议与完整性校验（输入边界仅接入这两项） |
| `cloudleaf-translation` | 独立后台翻译服务、双语词典检索、逐次授权与任务状态机 |
| `cloudleaf-offline` | [固定本地 Marian 模型](crates/cloudleaf-offline/README.md)的 CPU 整句推理、校验及导入管理 |
| `cloudleaf-translation-panel` / `cloudleaf-translation-worker` | [独立翻译面板/Broker](apps/cloudleaf-translation-panel/README.md)、安全凭据与离线推理 Worker |
| `cloudleaf-bridge` | 输入候选、翻译任务与宿主提交事务的无窗口桥接 |
| `adapters/linux` / `adapters/macos` / `adapters/settings-ui` | Fcitx5 C++ 插件、IMK Objective-C 控制器与 GTK4/AppKit 原生设置/预览程序 |

产品核心不直接写日志，不保存完整输入历史。候选注释不进入提交文本；只有可信 `Applied` 才允许产生自动学习凭据，`Unknown` 严禁自动重试或自动学习。

代码与项目手写数据采用 MIT 许可证；第三方依赖与词典来源见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。架构与历史文档见 [算法设计](docs/algorithm-design.md)、[平台契约](docs/core-platform-contract.md)、[Windows TSF 设计](docs/windows-tsf-design.md) 与 [Round 21 桥接设计](docs/reports/round-21/integration-round21-design.md)。

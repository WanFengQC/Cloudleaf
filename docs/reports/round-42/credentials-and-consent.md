# Round 42 凭据与一次发送授权

Linux 在当前会话加载系统 libsecret，使用 Secret Service 的默认集合和 Cloudleaf 独立条目属性。macOS 使用 Security.framework 的 Generic Password 条目，范围为当前用户的默认 Keychain。设置中心与翻译 Broker 由同一个面板可执行文件处理凭据，沿用完整端点的哈希引用。设置界面只读取状态。无服务、锁定、拒绝和无匹配凭据分别处理。设置文档、进程参数、环境变量与普通日志均无需保存密钥。 [Secret Service 规范](https://specifications.freedesktop.org/secret-service/latest-single/) · [Apple Keychain 说明](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)

## 发送边界

网络和本机回环均先进入等待授权状态。原生界面显示原文、方向、服务类型和去除路径的来源。单次允许操作绑定当前请求、原文、文档、焦点、资源和配置修订。Broker 发起请求前重新读取主配置。显示旧任务、拒绝、取消、修改配置和关闭时不转入发送。离线输入和词典查询独立于凭据服务。

## 复现

在 Linux 隔离会话运行。脚本创建独立 GNOME 密钥环，覆盖保存、读取、删除、锁定及总线权限拒绝。回环服务器验证生产设置入口写入的凭据由原生 Broker 读出，测试不同端点及删除后继续请求均收到零次连接。

```sh
bash scripts/replay_round42_secret_service.sh cargo test -p cloudleaf-translation-panel --test native_broker --locked --offline settings_saved_key_is_used_by_native_broker -- --exact --nocapture
```

在一次性 macOS GitHub Hosted Runner 运行。第一条命令使用独立 Keychain 实例验证系统读写和锁定。第二条用隔离钥匙串验证设置与 Broker 共享同一可执行文件身份及回环请求。测试结束后恢复该运行器先前的默认 Keychain。对系统权限拒绝的分类另有单元测试。

```sh
CLOUDLEAF_R42_KEYCHAIN_ISOLATED=1 cargo test -p cloudleaf-translation-panel --lib --locked --offline round42_keychain -- --nocapture
CLOUDLEAF_R42_KEYCHAIN_ISOLATED=1 cargo test -p cloudleaf-translation-panel --test native_broker --locked --offline settings_saved_key_is_used_by_native_broker -- --exact --nocapture
```

Windows 开发机上的 Linux 和 macOS 凭据绑定定向 Clippy 只验证类型和静态检查。首次回放类型检查发现标准输入移动后重用及 macOS 回放引用了私有的状态别名，已修复并保留失败记录。隔离系统服务执行和精确远程结果见本轮汇总。用户真实桌面、正式签名与公网服务请求均待独立验收。

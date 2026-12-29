# 更新日志

## 0.2.2

- 修复应用内更新在开启系统代理环境下的网络连接问题：
  - 为 `reqwest` 启用 `system-proxy` 与 `http2` 特性，自动读取 Windows 注册表系统代理并遵守 `ProxyOverride` 本地绕过规则；
  - 展开底层网络错误链（`format_error_chain`），清晰展示超时、代理、DNS 或 TLS 具体故障原因。
- 版本号 0.2.1 → 0.2.2（package.json / Cargo.toml / tauri.conf.json / Cargo.lock 同步）。

## 0.2.1

- 修复热更新重启与 `tauri-plugin-single-instance` 的并发竞态：
  - 热更新拉起新进程携带 `--wait-pid` 时，在初始化数据库和单实例锁之前同步等待旧进程退出，防止新进程被误判为重复启动而直接退出。
- 更新弹窗升级为一键到底体验：
  - 非开发构建点击「一键更新并重启」（不可写目录回退时为「下载并启动安装」）后自动完成下载、SHA-256 / PE 版本校验并立即重启或启动安装程序；
  - 保留取消下载防误重启守卫与重启失败免重下重试。
- 版本号 0.2.0 → 0.2.1（package.json / Cargo.toml / tauri.conf.json / Cargo.lock 同步）。

## 0.2.0

- 新增检查更新 + 一键重启更新（GitHub Releases 单源）：
  - 启动时静默检查，侧边栏底部「检查更新」可手动检查，有新版顶部横幅提示；
  - 更新清单走 `releases/latest/download/latest.json`，资产 URL 精确绑定 Tag 与文件名；
  - SHA256SUMS.txt 强制校验、只升不降、逐跳重定向白名单；
  - 下载后校验 PE 内嵌版本号必须等于目标版本；
  - 后端下载会话制 apply（前端只回传 session_id），便携版同目录热替换重启，
    目录不可写时回退安装包；
  - 模式复用 lite-office 的 updater，本项目无老客户端包袱，只接 GitHub 单源，
    代码结构保留兜底源扩展点。
- 版本号 0.1.0 → 0.2.0（package.json / Cargo.toml / tauri.conf.json / 锁文件同步）。

> 注意：0.1.0 老版本没有更新机制，升到 0.2.0 需手动下载安装一次；
> 之后版本即可在应用内一键更新。

## 0.1.0

- 首个版本：轻量零侵入 SSH 服务器监控与自动告警桌面工具
  （监控总览、服务器配置、SSH 密钥、文件管理、SSH 终端、Docker / 数据库 /
  Gitea / RabbitMQ / 端口管理、自动告警、运维接管）。

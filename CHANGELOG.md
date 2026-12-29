# 更新日志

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

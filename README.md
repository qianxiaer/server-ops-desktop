# ServerOps — 服务器运维桌面端

轻量、零侵入的 SSH 服务器监控与运维桌面工具（Tauri 2 + Rust + Vue 3）。通过 SSH 连接服务器，不需要在服务器上安装 agent。

## 功能

- **服务器管理**：多台服务器配置、连接状态、资源监控仪表盘（CPU / 内存 / 磁盘 / 网络）
- **SSH 终端**：内嵌终端（xterm.js），支持多会话
- **SSH 密钥管理**：密钥对生成、导入、远端扫描与部署管理
- **文件管理**：SFTP 文件浏览、上传下载
- **Docker 管理**：容器与镜像查看、启停、日志
- **数据库管理**：MySQL / Redis 等数据库连接与管理
- **Gitea 管理**：自建 Gitea 实例的仓库、用户与 HTTPS 配置管理
- **RabbitMQ 管理**：队列、交换机与连接查看
- **端口管理**：服务器监听端口扫描与防火墙相关查看
- **告警**：阈值告警，支持邮件、飞书等通知渠道
- **运维工具**：常用运维操作集合

## 安全说明

- 服务器口令、API 密钥、令牌等凭据不落明文文件：勾选记住时写入 Windows 凭据管理器，否则仅保存在进程内存中。
- SSH 私钥由本地保险库加密管理，主密钥存放在系统凭据管理器。

## 技术栈

- 前端：Vue 3 + TypeScript + Vite，xterm.js 终端，Lucide 图标
- 后端：Rust + Tauri 2，russh（SSH）/ russh-sftp，rusqlite（本地 SQLite），keyring（系统凭据管理器），reqwest、lettre（邮件通知）

## 运行与构建

需要 Node.js、pnpm 与 Rust 工具链（Windows 上还需 MSVC 构建工具与 WebView2）。

```bash
pnpm install
pnpm exec tauri dev      # 开发运行
pnpm exec tauri build    # 打包安装包
```

## 目录结构

```
src/                前端（Vue 3）
  views/            各功能页面（仪表盘、服务器、终端、Docker、数据库、Gitea、RabbitMQ、端口、告警等）
  api/tauri.ts      前端调用后端的命令封装
src-tauri/src/      Rust 后端
  ssh/ ssh_keys/    SSH 连接、配置导入与密钥管理
  docker/ database/ gitea/ rabbitmq/ ports/ files/ monitor/ alert/ ops/
  db/ secret/       本地数据库与凭据安全存储
```

## 迁移说明（2026-12-28）

本仓库由自建 Gitea 迁移到 GitHub，为代码文本快照：原 git 历史保留在 Gitea 备份中；`src-tauri/icons/` 下 4 个图标二进制未随快照迁移，打包前需补齐图标文件。

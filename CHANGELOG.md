# 更新日志

## 0.3.2

- 新增节点级 SSH 代理连接支持，解决本机直连服务器 TCP 端口受阻/超时问题：
  - 支持三种模式：**直连（默认）**、**跟随系统代理**（自动读取 Windows 注册表系统代理及 `ProxyOverride` 绕过规则，并兼容环境变量 `ALL_PROXY`/`HTTPS_PROXY`/`HTTP_PROXY`）、**自定义代理**（支持 HTTP `CONNECT` 与 SOCKS5 隧道，支持账密认证及凭据管理器加密保存）；
  - 统一接入 `establish_connection`（`russh::client::connect_stream`），覆盖监控采集、SSH 终端、SFTP 文件管理、端口转发及连接测试全链路；
  - 直连超时若检测到本机已开启系统代理，在错误信息中附带切换提示以辅助快速排查。
- 版本号 0.3.1 → 0.3.2（package.json / Cargo.toml / tauri.conf.json / Cargo.lock 同步）。

## 0.3.1

- 升级桌面级右键菜单系统：
  - 新增全局右键菜单协调器（`useContextMenu.ts`），确保全局单实例互斥展示；
  - 升级通用 `ContextMenu` 组件：支持暗色毛玻璃表面、标题/副标题、分组分割线、角标/快捷键提示、`keepOpen` 原位勾选实时刷新、二级子菜单悬停延迟与四向防溢出、入场过渡与 `prefers-reduced-motion` 适配、完整 ARIA 语义与键盘导航/焦点恢复；
  - 在 `:root` 启用 `color-scheme: dark` 保持 WebView2 原生控件暗色外观一致。
- 接入全局桌面右键策略与侧边栏单机菜单：
  - 保留输入框/编辑区原生菜单，选中文本时提供「复制选中文本」，屏蔽其余空白区域的浏览器默认菜单；
  - 为侧边栏当前服务器身份卡片补全快捷右键菜单。
- 补全未覆盖页面的右键菜单：
  - 「监控总览」节点卡片/列表行右键菜单（含按单服启用模块动态生成的「直达模块」子菜单、标签/菜单配置与「调整顺序」子菜单）及整页空白处右键视图切换与筛选重置菜单；
  - 「RabbitMQ 管理」（队列、交换机、绑定、连接、远程备份）、「SSH 终端」标签栏（保留终端画布选区复制/粘贴）与「自动告警」（规则快速启停、通知渠道、告警历史）补全右键菜单。
- 版本号 0.3.0 → 0.3.1（package.json / Cargo.toml / tauri.conf.json / Cargo.lock 同步）。

## 0.3.0

- 重构两级导航架构与单服务器专属菜单：
  - 软件首页仅保留「监控总览」与「服务器配置」两个主菜单入口，全局「SSH 密钥库」「告警中心」入口收拢至「服务器配置」顶部工具栏；
  - 点击具体服务器后进入单服工作区，仅展示该服务器定制的功能菜单（支持每台服务器独立配置菜单项）；
  - 新增「一键探测远端环境」（`probe_server_capabilities`），自动识别远端是否部署 Docker / 宝塔 / 数据库 / RabbitMQ 并推荐勾选对应菜单。
- 升级「监控总览」视图：
  - 新增卡片视图与列表视图切换（支持 `localStorage` 记忆与平滑过渡）；
  - 新增服务器标签配置、多标签组合筛选及快捷编辑弹窗；
  - 新增拖拽排序与 FLIP 平滑让位动效（支持键盘 `Alt+方向键` 与排序事务持久化）。
- 修复 RabbitMQ 探测与 CLI 故障：
  - 修复容器内 `rabbitmqctl` 命令逃逸宿主机与 `--formatter=tsv` 参数顺序导致的 `exit 127` 报错；
  - 增强 Docker / Systemd / 原生进程三通道及非默认监听端口（`RABBITMQ_MANAGEMENT_PORT`、`rabbitmq-diagnostics listeners`）自动识别，并补齐队列页 CLI 自动降级。
- 移除 Gitea 模块（前后端源码、页面入口与配置项，保留旧版 SQLite 数据库与历史导出 JSON 兼容性）。
- 版本号 0.2.2 → 0.3.0（package.json / Cargo.toml / tauri.conf.json / Cargo.lock 同步）。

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

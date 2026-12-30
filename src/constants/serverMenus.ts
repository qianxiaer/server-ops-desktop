import type { ServerConfig } from '../api/tauri'

export type ServerMenuKey =
  | 'overview'
  | 'terminal'
  | 'files'
  | 'docker'
  | 'database'
  | 'rabbitmq'
  | 'ports'
  | 'ops'
  | 'ssh_keys'
  | 'alerts'

export interface ServerMenuItemDef {
  key: ServerMenuKey
  label: string
  description: string
  group: 'core' | 'service' | 'security'
  required?: boolean
}

export const SERVER_MENU_ITEMS: ServerMenuItemDef[] = [
  {
    key: 'overview',
    label: '节点监控',
    description: '实时 CPU / 内存 / 磁盘 / 网卡速率与历史趋势曲线',
    group: 'core',
    required: true,
  },
  {
    key: 'terminal',
    label: 'SSH 终端',
    description: '内嵌 xterm.js 交互终端与快捷命令执行',
    group: 'core',
  },
  {
    key: 'files',
    label: '文件管理',
    description: 'SFTP 目录浏览、上传下载与远端文件操作',
    group: 'core',
  },
  {
    key: 'ports',
    label: '端口管理',
    description: '监听端口扫描与宝塔防火墙端口联动',
    group: 'core',
  },
  {
    key: 'ops',
    label: '运维接管',
    description: 'Systemd 服务控制、快捷命令与操作审计日志',
    group: 'core',
  },
  {
    key: 'docker',
    label: 'Docker 管理',
    description: '容器、镜像、Compose 编排、网络与数据卷管理',
    group: 'service',
  },
  {
    key: 'database',
    label: '数据库管理',
    description: 'MySQL / Redis / PgSQL / MongoDB 实例与备份接管',
    group: 'service',
  },
  {
    key: 'rabbitmq',
    label: 'RabbitMQ 管理',
    description: '队列、交换机、连接监控、CLI 应急与备份',
    group: 'service',
  },
  {
    key: 'ssh_keys',
    label: 'SSH 密钥',
    description: '当前服务器公钥授权、本机密钥对及 sshd 安全策略',
    group: 'security',
  },
  {
    key: 'alerts',
    label: '自动告警',
    description: '当前节点阈值告警规则、通知渠道与告警历史',
    group: 'security',
  },
]

export const ALL_SERVER_MENU_KEYS: ServerMenuKey[] = SERVER_MENU_ITEMS.map((m) => m.key)

export const BASIC_SERVER_MENU_KEYS: ServerMenuKey[] = [
  'overview',
  'terminal',
  'files',
  'ports',
  'ops',
  'ssh_keys',
  'alerts',
]

const VALID_KEY_SET = new Set<string>(ALL_SERVER_MENU_KEYS)

/**
 * 解析当前服务器应当显示的菜单列表：
 * - `enabledMenus === null/undefined` 时兼容老数据，展示全量菜单；
 * - 自定义数组则按标准菜单序输出，并强制保留 `overview` 在首位。
 */
export function resolveEnabledMenus(server: ServerConfig | null | undefined): ServerMenuKey[] {
  if (!server || server.enabledMenus === null || server.enabledMenus === undefined) {
    return [...ALL_SERVER_MENU_KEYS]
  }
  const picked = new Set(server.enabledMenus.filter((k) => VALID_KEY_SET.has(k)))
  picked.add('overview')
  return ALL_SERVER_MENU_KEYS.filter((k) => picked.has(k))
}

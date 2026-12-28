use std::path::PathBuf;
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AlertChannel, AlertChannelInput, AlertEvent, AlertRule, AlertRuleInput, DiskPartition,
    GiteaAccount, MetricSample, OpsAuditLog, QuickCommand, QuickCommandInput, ServerConfig,
    ServerInput, SshKeyRecord,
};

pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    pub fn open_default() -> Result<Self, String> {
        let base = dirs::data_dir()
            .ok_or_else(|| "无法定位系统 AppData 目录".to_string())?
            .join("server-ops-desktop");
        std::fs::create_dir_all(&base)
            .map_err(|e| format!("创建数据目录失败 {}: {}", base.display(), e))?;
        let db_path: PathBuf = base.join("server_ops.db");
        let conn = Connection::open(&db_path)
            .map_err(|e| format!("打开数据库失败 {}: {}", db_path.display(), e))?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("打开内存数据库失败: {}", e))?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS servers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT '默认分组',
                remark TEXT NOT NULL DEFAULT '',
                host TEXT NOT NULL,
                port INTEGER NOT NULL DEFAULT 22,
                username TEXT NOT NULL DEFAULT 'root',
                auth_type TEXT NOT NULL DEFAULT 'password',
                key_path TEXT NOT NULL DEFAULT '',
                ssh_key_id INTEGER,
                remember_secret INTEGER NOT NULL DEFAULT 1,
                connect_timeout_sec INTEGER NOT NULL DEFAULT 10,
                keepalive_sec INTEGER NOT NULL DEFAULT 30,
                poll_interval_sec INTEGER NOT NULL DEFAULT 10,
                max_backoff_sec INTEGER NOT NULL DEFAULT 60,
                auto_connect INTEGER NOT NULL DEFAULT 1,
                host_fingerprint TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                os_info TEXT NOT NULL DEFAULT '',
                has_docker INTEGER NOT NULL DEFAULT 0,
                bt_panel_url TEXT NOT NULL DEFAULT '',
                bt_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1,
                bt_api_enabled INTEGER NOT NULL DEFAULT 0,
                gitea_enabled INTEGER NOT NULL DEFAULT 0,
                gitea_url TEXT NOT NULL DEFAULT '',
                gitea_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1,
                gitea_deploy_hint TEXT NOT NULL DEFAULT '',
                rmq_enabled INTEGER NOT NULL DEFAULT 0,
                rmq_url TEXT NOT NULL DEFAULT '',
                rmq_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1,
                rmq_username TEXT NOT NULL DEFAULT '',
                rmq_deploy_hint TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS metric_samples (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                ts INTEGER NOT NULL,
                online INTEGER NOT NULL,
                cpu_pct REAL NOT NULL,
                load_1m REAL NOT NULL,
                load_5m REAL NOT NULL,
                load_15m REAL NOT NULL,
                mem_used_bytes INTEGER NOT NULL,
                mem_total_bytes INTEGER NOT NULL,
                mem_pct REAL NOT NULL,
                swap_used_bytes INTEGER NOT NULL,
                swap_total_bytes INTEGER NOT NULL,
                disk_max_pct REAL NOT NULL,
                disks_json TEXT NOT NULL,
                net_rx_bps INTEGER NOT NULL,
                net_tx_bps INTEGER NOT NULL,
                uptime_sec INTEGER NOT NULL,
                FOREIGN KEY(server_id) REFERENCES servers(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_samples_server_ts ON metric_samples(server_id, ts DESC);

            CREATE TABLE IF NOT EXISTS alert_channels (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                channel_type TEXT NOT NULL,
                config_json TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS alert_rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER,
                name TEXT NOT NULL,
                metric_type TEXT NOT NULL,
                threshold REAL NOT NULL,
                consecutive_hits INTEGER NOT NULL DEFAULT 3,
                cooldown_sec INTEGER NOT NULL DEFAULT 900,
                channel_ids_json TEXT NOT NULL DEFAULT '[]',
                notify_recovery INTEGER NOT NULL DEFAULT 1,
                auto_heal_enabled INTEGER NOT NULL DEFAULT 0,
                auto_heal_cmd TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                FOREIGN KEY(server_id) REFERENCES servers(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS alert_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                rule_id INTEGER NOT NULL,
                server_id INTEGER NOT NULL,
                server_name TEXT NOT NULL,
                rule_name TEXT NOT NULL,
                state TEXT NOT NULL,
                metric_type TEXT NOT NULL,
                metric_value REAL NOT NULL,
                threshold REAL NOT NULL,
                message TEXT NOT NULL,
                notified_status TEXT NOT NULL DEFAULT '',
                auto_heal_output TEXT NOT NULL DEFAULT '',
                triggered_at INTEGER NOT NULL,
                resolved_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_alert_events_ts ON alert_events(triggered_at DESC);

            CREATE TABLE IF NOT EXISTS quick_commands (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                category TEXT NOT NULL,
                command TEXT NOT NULL,
                require_confirm INTEGER NOT NULL DEFAULT 0,
                is_builtin INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ops_audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                server_name TEXT NOT NULL,
                source TEXT NOT NULL,
                command TEXT NOT NULL,
                exit_code INTEGER NOT NULL,
                output_preview TEXT NOT NULL,
                executed_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_audit_ts ON ops_audit_logs(executed_at DESC);

            CREATE TABLE IF NOT EXISTS gitea_accounts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                server_id INTEGER NOT NULL,
                label TEXT NOT NULL DEFAULT '',
                username TEXT NOT NULL DEFAULT '',
                full_name TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL DEFAULT '',
                is_admin INTEGER NOT NULL DEFAULT 0,
                is_active INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                FOREIGN KEY(server_id) REFERENCES servers(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_gitea_accounts_server ON gitea_accounts(server_id, is_active DESC, id ASC);

            CREATE TABLE IF NOT EXISTS ssh_keys (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT '默认分组',
                remark TEXT NOT NULL DEFAULT '',
                storage_mode TEXT NOT NULL DEFAULT 'vault',
                algorithm TEXT NOT NULL DEFAULT '',
                key_bits INTEGER NOT NULL DEFAULT 0,
                fingerprint TEXT NOT NULL DEFAULT '',
                public_key TEXT NOT NULL DEFAULT '',
                comment TEXT NOT NULL DEFAULT '',
                file_path TEXT NOT NULL DEFAULT '',
                private_key_enc TEXT NOT NULL DEFAULT '',
                has_passphrase INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_ssh_keys_fp ON ssh_keys(fingerprint);
            "#,
        )
        .map_err(|e| format!("初始化数据库结构失败: {}", e))?;

        self.migrate_servers_columns(&conn)?;
        self.seed_defaults(&conn)?;
        Ok(())
    }

    fn migrate_servers_columns(&self, conn: &Connection) -> Result<(), String> {
        let mut stmt = conn
            .prepare("PRAGMA table_info(servers)")
            .map_err(|e| e.to_string())?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();

        let migrations = [
            ("bt_panel_url", "ALTER TABLE servers ADD COLUMN bt_panel_url TEXT NOT NULL DEFAULT ''"),
            ("bt_via_ssh_tunnel", "ALTER TABLE servers ADD COLUMN bt_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1"),
            ("bt_api_enabled", "ALTER TABLE servers ADD COLUMN bt_api_enabled INTEGER NOT NULL DEFAULT 0"),
            ("gitea_enabled", "ALTER TABLE servers ADD COLUMN gitea_enabled INTEGER NOT NULL DEFAULT 0"),
            ("gitea_url", "ALTER TABLE servers ADD COLUMN gitea_url TEXT NOT NULL DEFAULT ''"),
            ("gitea_via_ssh_tunnel", "ALTER TABLE servers ADD COLUMN gitea_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1"),
            ("gitea_deploy_hint", "ALTER TABLE servers ADD COLUMN gitea_deploy_hint TEXT NOT NULL DEFAULT ''"),
            ("rmq_enabled", "ALTER TABLE servers ADD COLUMN rmq_enabled INTEGER NOT NULL DEFAULT 0"),
            ("rmq_url", "ALTER TABLE servers ADD COLUMN rmq_url TEXT NOT NULL DEFAULT ''"),
            ("rmq_via_ssh_tunnel", "ALTER TABLE servers ADD COLUMN rmq_via_ssh_tunnel INTEGER NOT NULL DEFAULT 1"),
            ("rmq_username", "ALTER TABLE servers ADD COLUMN rmq_username TEXT NOT NULL DEFAULT ''"),
            ("rmq_deploy_hint", "ALTER TABLE servers ADD COLUMN rmq_deploy_hint TEXT NOT NULL DEFAULT ''"),
            ("ssh_key_id", "ALTER TABLE servers ADD COLUMN ssh_key_id INTEGER"),
        ];
        for (col, sql) in migrations {
            if !cols.iter().any(|c| c == col) {
                conn.execute(sql, [])
                    .map_err(|e| format!("迁移列 {} 失败: {}", col, e))?;
            }
        }
        Ok(())
    }

    fn seed_defaults(&self, conn: &Connection) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let cmd_count: i64 = conn
            .query_row("SELECT COUNT(1) FROM quick_commands", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if cmd_count == 0 {
            let builtins = [
                ("内存占用 Top 10 进程", "资源排查", "ps aux --sort=-%mem | head -n 11", 0),
                ("CPU 占用 Top 10 进程", "资源排查", "ps aux --sort=-%cpu | head -n 11", 0),
                ("监听端口总览", "网络诊断", "ss -tulnp || netstat -tulnp", 0),
                ("根目录空间 Top 10", "磁盘分析", "du -h --max-depth=1 / 2>/dev/null | sort -hr | head -n 10", 0),
                ("Nginx 配置语法校验", "Web 服务", "nginx -t 2>&1", 0),
                ("最近系统错误日志", "日志排查", "journalctl -p err -n 40 --no-pager 2>/dev/null || tail -n 40 /var/log/messages /var/log/syslog 2>/dev/null", 0),
            ];
            for (name, cat, cmd, confirm) in builtins {
                conn.execute(
                    "INSERT INTO quick_commands (name, category, command, require_confirm, is_builtin, created_at) VALUES (?1, ?2, ?3, ?4, 1, ?5)",
                    params![name, cat, cmd, confirm, now],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        let ch_count: i64 = conn
            .query_row("SELECT COUNT(1) FROM alert_channels", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if ch_count == 0 {
            conn.execute(
                "INSERT INTO alert_channels (name, channel_type, config_json, enabled, created_at, updated_at) VALUES (?1, 'desktop', '{}', 1, ?2, ?2)",
                params!["Windows 桌面弹窗通知", now],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn list_servers(&self) -> Result<Vec<ServerConfig>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, group_name, remark, host, port, username, auth_type, key_path, ssh_key_id,
                 remember_secret, connect_timeout_sec, keepalive_sec, poll_interval_sec, max_backoff_sec,
                 auto_connect, host_fingerprint, enabled, os_info, has_docker,
                 bt_panel_url, bt_via_ssh_tunnel, bt_api_enabled,
                 gitea_enabled, gitea_url, gitea_via_ssh_tunnel, gitea_deploy_hint,
                 rmq_enabled, rmq_url, rmq_via_ssh_tunnel, rmq_username, rmq_deploy_hint,
                 created_at, updated_at
                 FROM servers ORDER BY group_name ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok(Self::map_server_row(row)))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_server(&self, id: i64) -> Result<Option<ServerConfig>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, name, group_name, remark, host, port, username, auth_type, key_path, ssh_key_id,
             remember_secret, connect_timeout_sec, keepalive_sec, poll_interval_sec, max_backoff_sec,
             auto_connect, host_fingerprint, enabled, os_info, has_docker,
             bt_panel_url, bt_via_ssh_tunnel, bt_api_enabled,
             gitea_enabled, gitea_url, gitea_via_ssh_tunnel, gitea_deploy_hint,
             rmq_enabled, rmq_url, rmq_via_ssh_tunnel, rmq_username, rmq_deploy_hint,
             created_at, updated_at
             FROM servers WHERE id = ?1",
            params![id],
            |row| Ok(Self::map_server_row(row)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    fn map_server_row(row: &rusqlite::Row<'_>) -> ServerConfig {
        ServerConfig {
            id: row.get(0).unwrap_or(0),
            name: row.get(1).unwrap_or_default(),
            group_name: row.get(2).unwrap_or_default(),
            remark: row.get(3).unwrap_or_default(),
            host: row.get(4).unwrap_or_default(),
            port: row.get::<_, i64>(5).unwrap_or(22) as u16,
            username: row.get(6).unwrap_or_default(),
            auth_type: row.get(7).unwrap_or_else(|_| "password".to_string()),
            key_path: row.get(8).unwrap_or_default(),
            ssh_key_id: row.get::<_, Option<i64>>(9).unwrap_or(None),
            ssh_key_name: String::new(),
            remember_secret: row.get::<_, i64>(10).unwrap_or(1) != 0,
            has_saved_secret: false,
            connect_timeout_sec: row.get::<_, i64>(11).unwrap_or(10) as u64,
            keepalive_sec: row.get::<_, i64>(12).unwrap_or(30) as u64,
            poll_interval_sec: row.get::<_, i64>(13).unwrap_or(10) as u64,
            max_backoff_sec: row.get::<_, i64>(14).unwrap_or(60) as u64,
            auto_connect: row.get::<_, i64>(15).unwrap_or(1) != 0,
            host_fingerprint: row.get(16).unwrap_or_default(),
            enabled: row.get::<_, i64>(17).unwrap_or(1) != 0,
            os_info: row.get(18).unwrap_or_default(),
            has_docker: row.get::<_, i64>(19).unwrap_or(0) != 0,
            bt_panel_url: row.get(20).unwrap_or_default(),
            bt_via_ssh_tunnel: row.get::<_, i64>(21).unwrap_or(1) != 0,
            bt_api_enabled: row.get::<_, i64>(22).unwrap_or(0) != 0,
            has_saved_bt_key: false,
            gitea_enabled: row.get::<_, i64>(23).unwrap_or(0) != 0,
            gitea_url: row.get(24).unwrap_or_default(),
            gitea_via_ssh_tunnel: row.get::<_, i64>(25).unwrap_or(1) != 0,
            gitea_deploy_hint: row.get(26).unwrap_or_default(),
            has_saved_gitea_token: false,
            rmq_enabled: row.get::<_, i64>(27).unwrap_or(0) != 0,
            rmq_url: row.get(28).unwrap_or_default(),
            rmq_via_ssh_tunnel: row.get::<_, i64>(29).unwrap_or(1) != 0,
            rmq_username: row.get(30).unwrap_or_default(),
            rmq_deploy_hint: row.get(31).unwrap_or_default(),
            has_saved_rmq_password: false,
            created_at: row.get(32).unwrap_or(0),
            updated_at: row.get(33).unwrap_or(0),
        }
    }

    pub fn upsert_server(&self, input: &ServerInput) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let port = if input.port == 0 { 22 } else { input.port };
        let poll = input.poll_interval_sec.max(3);
        let timeout = input.connect_timeout_sec.max(3);
        let keepalive = input.keepalive_sec.max(10);
        let max_backoff = input.max_backoff_sec.max(15);

        if let Some(id) = input.id {
            conn.execute(
                "UPDATE servers SET name=?1, group_name=?2, remark=?3, host=?4, port=?5, username=?6,
                 auth_type=?7, key_path=?8, ssh_key_id=?9, remember_secret=?10, connect_timeout_sec=?11, keepalive_sec=?12,
                 poll_interval_sec=?13, max_backoff_sec=?14, auto_connect=?15, enabled=?16,
                 bt_panel_url=?17, bt_via_ssh_tunnel=?18, bt_api_enabled=?19,
                 gitea_enabled=?20, gitea_url=?21, gitea_via_ssh_tunnel=?22, gitea_deploy_hint=?23,
                 rmq_enabled=?24, rmq_url=?25, rmq_via_ssh_tunnel=?26, rmq_username=?27, rmq_deploy_hint=?28,
                 updated_at=?29
                 WHERE id=?30",
                params![
                    input.name.trim(),
                    input.group_name.trim(),
                    input.remark.trim(),
                    input.host.trim(),
                    port as i64,
                    input.username.trim(),
                    input.auth_type,
                    input.key_path.trim(),
                    input.ssh_key_id,
                    if input.remember_secret { 1 } else { 0 },
                    timeout as i64,
                    keepalive as i64,
                    poll as i64,
                    max_backoff as i64,
                    if input.auto_connect { 1 } else { 0 },
                    if input.enabled { 1 } else { 0 },
                    input.bt_panel_url.trim(),
                    if input.bt_via_ssh_tunnel { 1 } else { 0 },
                    if input.bt_api_enabled { 1 } else { 0 },
                    if input.gitea_enabled { 1 } else { 0 },
                    input.gitea_url.trim(),
                    if input.gitea_via_ssh_tunnel { 1 } else { 0 },
                    input.gitea_deploy_hint.trim(),
                    if input.rmq_enabled { 1 } else { 0 },
                    input.rmq_url.trim(),
                    if input.rmq_via_ssh_tunnel { 1 } else { 0 },
                    input.rmq_username.trim(),
                    input.rmq_deploy_hint.trim(),
                    now,
                    id,
                ],
            )
            .map_err(|e| format!("更新服务器失败: {}", e))?;
            Ok(id)
        } else {
            conn.execute(
                "INSERT INTO servers (name, group_name, remark, host, port, username, auth_type, key_path, ssh_key_id,
                 remember_secret, connect_timeout_sec, keepalive_sec, poll_interval_sec, max_backoff_sec,
                 auto_connect, host_fingerprint, enabled, os_info, has_docker,
                 bt_panel_url, bt_via_ssh_tunnel, bt_api_enabled,
                 gitea_enabled, gitea_url, gitea_via_ssh_tunnel, gitea_deploy_hint,
                 rmq_enabled, rmq_url, rmq_via_ssh_tunnel, rmq_username, rmq_deploy_hint,
                 created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, '', ?16, '', 0, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?29)",
                params![
                    input.name.trim(),
                    input.group_name.trim(),
                    input.remark.trim(),
                    input.host.trim(),
                    port as i64,
                    input.username.trim(),
                    input.auth_type,
                    input.key_path.trim(),
                    input.ssh_key_id,
                    if input.remember_secret { 1 } else { 0 },
                    timeout as i64,
                    keepalive as i64,
                    poll as i64,
                    max_backoff as i64,
                    if input.auto_connect { 1 } else { 0 },
                    if input.enabled { 1 } else { 0 },
                    input.bt_panel_url.trim(),
                    if input.bt_via_ssh_tunnel { 1 } else { 0 },
                    if input.bt_api_enabled { 1 } else { 0 },
                    if input.gitea_enabled { 1 } else { 0 },
                    input.gitea_url.trim(),
                    if input.gitea_via_ssh_tunnel { 1 } else { 0 },
                    input.gitea_deploy_hint.trim(),
                    if input.rmq_enabled { 1 } else { 0 },
                    input.rmq_url.trim(),
                    if input.rmq_via_ssh_tunnel { 1 } else { 0 },
                    input.rmq_username.trim(),
                    input.rmq_deploy_hint.trim(),
                    now,
                ],
            )
            .map_err(|e| format!("新增服务器失败: {}", e))?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn update_server_gitea_config(
        &self,
        id: i64,
        enabled: bool,
        url: &str,
        via_ssh_tunnel: bool,
        deploy_hint: &str,
    ) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET gitea_enabled=?1, gitea_url=?2, gitea_via_ssh_tunnel=?3, gitea_deploy_hint=?4, updated_at=?5 WHERE id=?6",
            params![
                if enabled { 1 } else { 0 },
                url.trim(),
                if via_ssh_tunnel { 1 } else { 0 },
                deploy_hint.trim(),
                now,
                id,
            ],
        )
        .map_err(|e| format!("更新 Gitea 配置失败: {}", e))?;
        Ok(())
    }

    pub fn update_server_rmq_config(
        &self,
        id: i64,
        enabled: bool,
        url: &str,
        via_ssh_tunnel: bool,
        username: &str,
        deploy_hint: &str,
    ) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET rmq_enabled=?1, rmq_url=?2, rmq_via_ssh_tunnel=?3, rmq_username=?4, rmq_deploy_hint=?5, updated_at=?6 WHERE id=?7",
            params![
                if enabled { 1 } else { 0 },
                url.trim(),
                if via_ssh_tunnel { 1 } else { 0 },
                username.trim(),
                deploy_hint.trim(),
                now,
                id,
            ],
        )
        .map_err(|e| format!("更新 RabbitMQ 配置失败: {}", e))?;
        Ok(())
    }

    pub fn delete_server(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM servers WHERE id = ?1", params![id])
            .map_err(|e| format!("删除服务器失败: {}", e))?;
        Ok(())
    }

    pub fn update_server_fingerprint(&self, id: i64, fingerprint: &str) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET host_fingerprint = ?1, updated_at = ?2 WHERE id = ?3",
            params![fingerprint, now, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_server_env(&self, id: i64, os_info: &str, has_docker: bool) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET os_info = ?1, has_docker = ?2, updated_at = ?3 WHERE id = ?4",
            params![os_info, if has_docker { 1 } else { 0 }, now, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn insert_metric_sample(&self, sample: &MetricSample) -> Result<i64, String> {
        let disks_json = serde_json::to_string(&sample.disks).unwrap_or_else(|_| "[]".to_string());
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO metric_samples (server_id, ts, online, cpu_pct, load_1m, load_5m, load_15m,
             mem_used_bytes, mem_total_bytes, mem_pct, swap_used_bytes, swap_total_bytes,
             disk_max_pct, disks_json, net_rx_bps, net_tx_bps, uptime_sec)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                sample.server_id,
                sample.ts,
                if sample.online { 1 } else { 0 },
                sample.cpu_pct,
                sample.load_1m,
                sample.load_5m,
                sample.load_15m,
                sample.mem_used_bytes as i64,
                sample.mem_total_bytes as i64,
                sample.mem_pct,
                sample.swap_used_bytes as i64,
                sample.swap_total_bytes as i64,
                sample.disk_max_pct,
                disks_json,
                sample.net_rx_bps as i64,
                sample.net_tx_bps as i64,
                sample.uptime_sec as i64,
            ],
        )
        .map_err(|e| format!("写入监控样本失败: {}", e))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_metric_history(&self, server_id: i64, limit: usize) -> Result<Vec<MetricSample>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, server_id, ts, online, cpu_pct, load_1m, load_5m, load_15m,
                 mem_used_bytes, mem_total_bytes, mem_pct, swap_used_bytes, swap_total_bytes,
                 disk_max_pct, disks_json, net_rx_bps, net_tx_bps, uptime_sec
                 FROM metric_samples WHERE server_id = ?1 ORDER BY ts DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![server_id, limit as i64], |row| {
                let disks_str: String = row.get(14)?;
                let disks: Vec<DiskPartition> =
                    serde_json::from_str(&disks_str).unwrap_or_default();
                Ok(MetricSample {
                    id: row.get(0)?,
                    server_id: row.get(1)?,
                    ts: row.get(2)?,
                    online: row.get::<_, i64>(3)? != 0,
                    cpu_pct: row.get(4)?,
                    load_1m: row.get(5)?,
                    load_5m: row.get(6)?,
                    load_15m: row.get(7)?,
                    mem_used_bytes: row.get::<_, i64>(8)? as u64,
                    mem_total_bytes: row.get::<_, i64>(9)? as u64,
                    mem_pct: row.get(10)?,
                    swap_used_bytes: row.get::<_, i64>(11)? as u64,
                    swap_total_bytes: row.get::<_, i64>(12)? as u64,
                    disk_max_pct: row.get(13)?,
                    disks,
                    net_rx_bps: row.get::<_, i64>(15)? as u64,
                    net_tx_bps: row.get::<_, i64>(16)? as u64,
                    uptime_sec: row.get::<_, i64>(17)? as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut list: Vec<MetricSample> = rows.filter_map(Result::ok).collect();
        list.reverse(); // 按时间升序方便前端画图
        Ok(list)
    }

    pub fn prune_old_samples(&self, retention_days: i64) -> Result<usize, String> {
        let cutoff = Utc::now().timestamp() - retention_days.max(1) * 86400;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM metric_samples WHERE ts < ?1", params![cutoff])
            .map_err(|e| e.to_string())
    }

    pub fn list_alert_channels(&self) -> Result<Vec<AlertChannel>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, channel_type, config_json, enabled, created_at, updated_at
                 FROM alert_channels ORDER BY id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let cfg_str: String = row.get(3)?;
                let config = serde_json::from_str(&cfg_str)
                    .unwrap_or_else(|_| serde_json::Value::Object(Default::default()));
                Ok(AlertChannel {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    channel_type: row.get(2)?,
                    config,
                    has_secret: false,
                    enabled: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn upsert_alert_channel(&self, input: &AlertChannelInput) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let cfg_str = serde_json::to_string(&input.config).unwrap_or_else(|_| "{}".to_string());
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(id) = input.id {
            conn.execute(
                "UPDATE alert_channels SET name=?1, channel_type=?2, config_json=?3, enabled=?4, updated_at=?5 WHERE id=?6",
                params![input.name.trim(), input.channel_type, cfg_str, if input.enabled { 1 } else { 0 }, now, id],
            )
            .map_err(|e| e.to_string())?;
            Ok(id)
        } else {
            conn.execute(
                "INSERT INTO alert_channels (name, channel_type, config_json, enabled, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![input.name.trim(), input.channel_type, cfg_str, if input.enabled { 1 } else { 0 }, now],
            )
            .map_err(|e| e.to_string())?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn delete_alert_channel(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM alert_channels WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_alert_rules(&self) -> Result<Vec<AlertRule>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, server_id, name, metric_type, threshold, consecutive_hits, cooldown_sec,
                 channel_ids_json, notify_recovery, auto_heal_enabled, auto_heal_cmd, enabled, created_at, updated_at
                 FROM alert_rules ORDER BY id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let ids_str: String = row.get(7)?;
                let channel_ids: Vec<i64> = serde_json::from_str(&ids_str).unwrap_or_default();
                Ok(AlertRule {
                    id: row.get(0)?,
                    server_id: row.get(1)?,
                    name: row.get(2)?,
                    metric_type: row.get(3)?,
                    threshold: row.get(4)?,
                    consecutive_hits: row.get::<_, i64>(5)? as u32,
                    cooldown_sec: row.get::<_, i64>(6)? as u64,
                    channel_ids,
                    notify_recovery: row.get::<_, i64>(8)? != 0,
                    auto_heal_enabled: row.get::<_, i64>(9)? != 0,
                    auto_heal_cmd: row.get(10)?,
                    enabled: row.get::<_, i64>(11)? != 0,
                    created_at: row.get(12)?,
                    updated_at: row.get(13)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn upsert_alert_rule(&self, input: &AlertRuleInput) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let ids_str = serde_json::to_string(&input.channel_ids).unwrap_or_else(|_| "[]".to_string());
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(id) = input.id {
            conn.execute(
                "UPDATE alert_rules SET server_id=?1, name=?2, metric_type=?3, threshold=?4,
                 consecutive_hits=?5, cooldown_sec=?6, channel_ids_json=?7, notify_recovery=?8,
                 auto_heal_enabled=?9, auto_heal_cmd=?10, enabled=?11, updated_at=?12 WHERE id=?13",
                params![
                    input.server_id,
                    input.name.trim(),
                    input.metric_type,
                    input.threshold,
                    input.consecutive_hits.max(1) as i64,
                    input.cooldown_sec.max(30) as i64,
                    ids_str,
                    if input.notify_recovery { 1 } else { 0 },
                    if input.auto_heal_enabled { 1 } else { 0 },
                    input.auto_heal_cmd.trim(),
                    if input.enabled { 1 } else { 0 },
                    now,
                    id,
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(id)
        } else {
            conn.execute(
                "INSERT INTO alert_rules (server_id, name, metric_type, threshold, consecutive_hits,
                 cooldown_sec, channel_ids_json, notify_recovery, auto_heal_enabled, auto_heal_cmd,
                 enabled, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                params![
                    input.server_id,
                    input.name.trim(),
                    input.metric_type,
                    input.threshold,
                    input.consecutive_hits.max(1) as i64,
                    input.cooldown_sec.max(30) as i64,
                    ids_str,
                    if input.notify_recovery { 1 } else { 0 },
                    if input.auto_heal_enabled { 1 } else { 0 },
                    input.auto_heal_cmd.trim(),
                    if input.enabled { 1 } else { 0 },
                    now,
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn delete_alert_rule(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM alert_rules WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn insert_alert_event(&self, ev: &AlertEvent) -> Result<i64, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO alert_events (rule_id, server_id, server_name, rule_name, state,
             metric_type, metric_value, threshold, message, notified_status, auto_heal_output,
             triggered_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                ev.rule_id,
                ev.server_id,
                ev.server_name,
                ev.rule_name,
                ev.state,
                ev.metric_type,
                ev.metric_value,
                ev.threshold,
                ev.message,
                ev.notified_status,
                ev.auto_heal_output,
                ev.triggered_at,
                ev.resolved_at,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_alert_events(&self, limit: usize) -> Result<Vec<AlertEvent>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, rule_id, server_id, server_name, rule_name, state, metric_type,
                 metric_value, threshold, message, notified_status, auto_heal_output,
                 triggered_at, resolved_at
                 FROM alert_events ORDER BY triggered_at DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(AlertEvent {
                    id: row.get(0)?,
                    rule_id: row.get(1)?,
                    server_id: row.get(2)?,
                    server_name: row.get(3)?,
                    rule_name: row.get(4)?,
                    state: row.get(5)?,
                    metric_type: row.get(6)?,
                    metric_value: row.get(7)?,
                    threshold: row.get(8)?,
                    message: row.get(9)?,
                    notified_status: row.get(10)?,
                    auto_heal_output: row.get(11)?,
                    triggered_at: row.get(12)?,
                    resolved_at: row.get(13)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn list_quick_commands(&self) -> Result<Vec<QuickCommand>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, category, command, require_confirm, is_builtin, created_at
                 FROM quick_commands ORDER BY is_builtin DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(QuickCommand {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    category: row.get(2)?,
                    command: row.get(3)?,
                    require_confirm: row.get::<_, i64>(4)? != 0,
                    is_builtin: row.get::<_, i64>(5)? != 0,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn upsert_quick_command(&self, input: &QuickCommandInput) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(id) = input.id {
            conn.execute(
                "UPDATE quick_commands SET name=?1, category=?2, command=?3, require_confirm=?4 WHERE id=?5",
                params![
                    input.name.trim(),
                    input.category.trim(),
                    input.command.trim(),
                    if input.require_confirm { 1 } else { 0 },
                    id
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(id)
        } else {
            conn.execute(
                "INSERT INTO quick_commands (name, category, command, require_confirm, is_builtin, created_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![
                    input.name.trim(),
                    input.category.trim(),
                    input.command.trim(),
                    if input.require_confirm { 1 } else { 0 },
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn delete_quick_command(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM quick_commands WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn insert_audit_log(&self, log: &OpsAuditLog) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO ops_audit_logs (server_id, server_name, source, command, exit_code, output_preview, executed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                log.server_id,
                log.server_name,
                log.source,
                log.command,
                log.exit_code,
                log.output_preview,
                log.executed_at,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_audit_logs(&self, limit: usize) -> Result<Vec<OpsAuditLog>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, server_id, server_name, source, command, exit_code, output_preview, executed_at
                 FROM ops_audit_logs ORDER BY executed_at DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(OpsAuditLog {
                    id: row.get(0)?,
                    server_id: row.get(1)?,
                    server_name: row.get(2)?,
                    source: row.get(3)?,
                    command: row.get(4)?,
                    exit_code: row.get(5)?,
                    output_preview: row.get(6)?,
                    executed_at: row.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    fn map_gitea_account_row(row: &rusqlite::Row<'_>) -> GiteaAccount {
        GiteaAccount {
            id: row.get(0).unwrap_or(0),
            server_id: row.get(1).unwrap_or(0),
            label: row.get(2).unwrap_or_default(),
            username: row.get(3).unwrap_or_default(),
            full_name: row.get(4).unwrap_or_default(),
            email: row.get(5).unwrap_or_default(),
            is_admin: row.get::<_, i64>(6).unwrap_or(0) != 0,
            is_active: row.get::<_, i64>(7).unwrap_or(0) != 0,
            has_token: false,
            created_at: row.get(8).unwrap_or(0),
            updated_at: row.get(9).unwrap_or(0),
        }
    }

    pub fn list_gitea_accounts(&self, server_id: i64) -> Result<Vec<GiteaAccount>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, server_id, label, username, full_name, email, is_admin, is_active, created_at, updated_at
                 FROM gitea_accounts WHERE server_id = ?1 ORDER BY is_active DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![server_id], |row| Ok(Self::map_gitea_account_row(row)))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_active_gitea_account(&self, server_id: i64) -> Result<Option<GiteaAccount>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, server_id, label, username, full_name, email, is_admin, is_active, created_at, updated_at
             FROM gitea_accounts WHERE server_id = ?1 AND is_active = 1 ORDER BY id ASC LIMIT 1",
            params![server_id],
            |row| Ok(Self::map_gitea_account_row(row)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn find_gitea_account_by_username(
        &self,
        server_id: i64,
        username: &str,
    ) -> Result<Option<GiteaAccount>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, server_id, label, username, full_name, email, is_admin, is_active, created_at, updated_at
             FROM gitea_accounts WHERE server_id = ?1 AND lower(username) = lower(?2) LIMIT 1",
            params![server_id, username.trim()],
            |row| Ok(Self::map_gitea_account_row(row)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn upsert_gitea_account(
        &self,
        id: Option<i64>,
        server_id: i64,
        label: &str,
        username: &str,
        full_name: &str,
        email: &str,
        is_admin: bool,
        set_active: bool,
    ) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let active_count: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM gitea_accounts WHERE server_id = ?1 AND is_active = 1",
                params![server_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let should_activate = set_active || active_count == 0;
        if should_activate {
            conn.execute(
                "UPDATE gitea_accounts SET is_active = 0 WHERE server_id = ?1",
                params![server_id],
            )
            .map_err(|e| e.to_string())?;
        }

        if let Some(acc_id) = id {
            let active_sql = if should_activate {
                ", is_active = 1"
            } else {
                ""
            };
            let sql = format!(
                "UPDATE gitea_accounts SET label=?1, username=?2, full_name=?3, email=?4, is_admin=?5, updated_at=?6{} WHERE id=?7 AND server_id=?8",
                active_sql
            );
            conn.execute(
                &sql,
                params![
                    label.trim(),
                    username.trim(),
                    full_name.trim(),
                    email.trim(),
                    if is_admin { 1 } else { 0 },
                    now,
                    acc_id,
                    server_id,
                ],
            )
            .map_err(|e| format!("更新 Gitea 账号失败: {}", e))?;
            Ok(acc_id)
        } else {
            conn.execute(
                "INSERT INTO gitea_accounts (server_id, label, username, full_name, email, is_admin, is_active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    server_id,
                    label.trim(),
                    username.trim(),
                    full_name.trim(),
                    email.trim(),
                    if is_admin { 1 } else { 0 },
                    if should_activate { 1 } else { 0 },
                    now,
                ],
            )
            .map_err(|e| format!("新增 Gitea 账号失败: {}", e))?;
            Ok(conn.last_insert_rowid())
        }
    }

    pub fn set_active_gitea_account(&self, server_id: i64, account_id: i64) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let exists: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM gitea_accounts WHERE id = ?1 AND server_id = ?2",
                params![account_id, server_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if exists == 0 {
            return Err("目标 Gitea 账号不存在".to_string());
        }
        conn.execute(
            "UPDATE gitea_accounts SET is_active = 0 WHERE server_id = ?1",
            params![server_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE gitea_accounts SET is_active = 1, updated_at = ?1 WHERE id = ?2 AND server_id = ?3",
            params![now, account_id, server_id],
        )
        .map_err(|e| format!("切换 Gitea 账号失败: {}", e))?;
        Ok(())
    }

    pub fn delete_gitea_account(&self, server_id: i64, account_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let was_active: i64 = conn
            .query_row(
                "SELECT is_active FROM gitea_accounts WHERE id = ?1 AND server_id = ?2",
                params![account_id, server_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(0);
        conn.execute(
            "DELETE FROM gitea_accounts WHERE id = ?1 AND server_id = ?2",
            params![account_id, server_id],
        )
        .map_err(|e| format!("删除 Gitea 账号失败: {}", e))?;
        if was_active != 0 {
            let next_id: Option<i64> = conn
                .query_row(
                    "SELECT id FROM gitea_accounts WHERE server_id = ?1 ORDER BY id ASC LIMIT 1",
                    params![server_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(nid) = next_id {
                let _ = conn.execute(
                    "UPDATE gitea_accounts SET is_active = 1 WHERE id = ?1",
                    params![nid],
                );
            }
        }
        Ok(())
    }

    // ───────────────────────── SSH 密钥库 CRUD ─────────────────────────

    fn map_ssh_key_row(row: &rusqlite::Row<'_>) -> SshKeyRecord {
        SshKeyRecord {
            id: row.get(0).unwrap_or(0),
            name: row.get(1).unwrap_or_default(),
            group_name: row.get(2).unwrap_or_default(),
            remark: row.get(3).unwrap_or_default(),
            storage_mode: row.get(4).unwrap_or_else(|_| "vault".to_string()),
            algorithm: row.get(5).unwrap_or_default(),
            key_bits: row.get::<_, i64>(6).unwrap_or(0) as u32,
            fingerprint: row.get(7).unwrap_or_default(),
            public_key: row.get(8).unwrap_or_default(),
            comment: row.get(9).unwrap_or_default(),
            file_path: row.get(10).unwrap_or_default(),
            private_key_enc: row.get(11).unwrap_or_default(),
            has_passphrase: row.get::<_, i64>(12).unwrap_or(0) != 0,
            created_at: row.get(13).unwrap_or(0),
            updated_at: row.get(14).unwrap_or(0),
        }
    }

    pub fn list_ssh_keys(&self) -> Result<Vec<SshKeyRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, group_name, remark, storage_mode, algorithm, key_bits,
                 fingerprint, public_key, comment, file_path, private_key_enc, has_passphrase,
                 created_at, updated_at
                 FROM ssh_keys ORDER BY group_name ASC, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok(Self::map_ssh_key_row(row)))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_ssh_key(&self, id: i64) -> Result<Option<SshKeyRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, name, group_name, remark, storage_mode, algorithm, key_bits,
             fingerprint, public_key, comment, file_path, private_key_enc, has_passphrase,
             created_at, updated_at
             FROM ssh_keys WHERE id = ?1",
            params![id],
            |row| Ok(Self::map_ssh_key_row(row)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    #[cfg(test)]
    pub fn find_ssh_key_by_fingerprint(&self, fp: &str) -> Result<Option<SshKeyRecord>, String> {
        if fp.trim().is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, name, group_name, remark, storage_mode, algorithm, key_bits,
             fingerprint, public_key, comment, file_path, private_key_enc, has_passphrase,
             created_at, updated_at
             FROM ssh_keys WHERE fingerprint = ?1 ORDER BY id ASC LIMIT 1",
            params![fp.trim()],
            |row| Ok(Self::map_ssh_key_row(row)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn insert_ssh_key(&self, rec: &SshKeyRecord) -> Result<i64, String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let group = if rec.group_name.trim().is_empty() {
            "默认分组"
        } else {
            rec.group_name.trim()
        };
        conn.execute(
            "INSERT INTO ssh_keys (name, group_name, remark, storage_mode, algorithm, key_bits,
             fingerprint, public_key, comment, file_path, private_key_enc, has_passphrase,
             created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                rec.name.trim(),
                group,
                rec.remark.trim(),
                rec.storage_mode.trim(),
                rec.algorithm.trim(),
                rec.key_bits as i64,
                rec.fingerprint.trim(),
                rec.public_key.trim(),
                rec.comment.trim(),
                rec.file_path.trim(),
                rec.private_key_enc,
                if rec.has_passphrase { 1 } else { 0 },
                now,
            ],
        )
        .map_err(|e| format!("保存 SSH 密钥失败: {}", e))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_ssh_key_meta(
        &self,
        id: i64,
        name: &str,
        group_name: &str,
        remark: &str,
        file_path: Option<&str>,
    ) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let group = if group_name.trim().is_empty() {
            "默认分组"
        } else {
            group_name.trim()
        };
        if let Some(fp) = file_path {
            conn.execute(
                "UPDATE ssh_keys SET name=?1, group_name=?2, remark=?3, file_path=?4, updated_at=?5 WHERE id=?6",
                params![name.trim(), group, remark.trim(), fp.trim(), now, id],
            )
            .map_err(|e| format!("更新 SSH 密钥信息失败: {}", e))?;
        } else {
            conn.execute(
                "UPDATE ssh_keys SET name=?1, group_name=?2, remark=?3, updated_at=?4 WHERE id=?5",
                params![name.trim(), group, remark.trim(), now, id],
            )
            .map_err(|e| format!("更新 SSH 密钥信息失败: {}", e))?;
        }
        Ok(())
    }

    pub fn update_ssh_key_vault_secret(
        &self,
        id: i64,
        private_key_enc: &str,
        has_passphrase: bool,
    ) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE ssh_keys SET private_key_enc=?1, has_passphrase=?2, updated_at=?3 WHERE id=?4",
            params![private_key_enc, if has_passphrase { 1 } else { 0 }, now, id],
        )
        .map_err(|e| format!("更新 SSH 密钥加密内容失败: {}", e))?;
        Ok(())
    }

    pub fn list_servers_by_ssh_key(&self, key_id: i64) -> Result<Vec<(i64, String)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id, name FROM servers WHERE ssh_key_id = ?1 ORDER BY id ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![key_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn unbind_servers_from_ssh_key(&self, key_id: i64) -> Result<Vec<i64>, String> {
        let now = Utc::now().timestamp();
        let bound = self.list_servers_by_ssh_key(key_id)?;
        let ids: Vec<i64> = bound.into_iter().map(|(id, _)| id).collect();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET ssh_key_id = NULL, updated_at = ?1 WHERE ssh_key_id = ?2",
            params![now, key_id],
        )
        .map_err(|e| format!("解绑服务器 SSH 密钥失败: {}", e))?;
        Ok(ids)
    }

    pub fn update_server_ssh_key_auth(&self, server_id: i64, key_id: i64) -> Result<(), String> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE servers SET auth_type = 'key', ssh_key_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![key_id, now, server_id],
        )
        .map_err(|e| format!("切换服务器为密钥认证失败: {}", e))?;
        Ok(())
    }

    pub fn delete_ssh_key(&self, id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM ssh_keys WHERE id = ?1", params![id])
            .map_err(|e| format!("删除 SSH 密钥失败: {}", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_server_and_metrics_crud() {
        let db = Database::open_in_memory().expect("open memory db");
        let cmds = db.list_quick_commands().unwrap();
        assert!(cmds.len() >= 6);

        let id = db
            .upsert_server(&ServerInput {
                id: None,
                name: "HK-Node".to_string(),
                group_name: "生产".to_string(),
                remark: "主站".to_string(),
                host: "1.2.3.4".to_string(),
                port: 2222,
                username: "root".to_string(),
                auth_type: "password".to_string(),
                key_path: String::new(),
                ssh_key_id: None,
                secret: None,
                remember_secret: true,
                connect_timeout_sec: 10,
                keepalive_sec: 30,
                poll_interval_sec: 10,
                max_backoff_sec: 60,
                auto_connect: true,
                enabled: true,
                bt_panel_url: "http://127.0.0.1:8888".to_string(),
                bt_via_ssh_tunnel: true,
                bt_api_enabled: true,
                bt_api_key: None,
                gitea_enabled: false,
                gitea_url: String::new(),
                gitea_via_ssh_tunnel: true,
                gitea_deploy_hint: String::new(),
                gitea_token: None,
                rmq_enabled: false,
                rmq_url: String::new(),
                rmq_via_ssh_tunnel: true,
                rmq_username: String::new(),
                rmq_deploy_hint: String::new(),
                rmq_password: None,
            })
            .unwrap();
        assert!(id > 0);

        let srv = db.get_server(id).unwrap().unwrap();
        assert_eq!(srv.port, 2222);
        assert_eq!(srv.name, "HK-Node");
        assert!(srv.bt_api_enabled);

        let sample = MetricSample {
            id: 0,
            server_id: id,
            ts: Utc::now().timestamp(),
            online: true,
            cpu_pct: 23.5,
            load_1m: 0.4,
            load_5m: 0.3,
            load_15m: 0.2,
            mem_used_bytes: 1024,
            mem_total_bytes: 4096,
            mem_pct: 25.0,
            swap_used_bytes: 0,
            swap_total_bytes: 0,
            disk_max_pct: 40.0,
            disks: vec![],
            net_rx_bps: 1000,
            net_tx_bps: 2000,
            uptime_sec: 3600,
        };
        db.insert_metric_sample(&sample).unwrap();
        let history = db.list_metric_history(id, 10).unwrap();
        assert_eq!(history.len(), 1);
        assert!((history[0].cpu_pct - 23.5).abs() < 0.01);

        db.delete_server(id).unwrap();
        assert!(db.get_server(id).unwrap().is_none());
    }

    #[test]
    fn test_legacy_servers_column_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE servers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT '默认分组',
                remark TEXT NOT NULL DEFAULT '',
                host TEXT NOT NULL,
                port INTEGER NOT NULL DEFAULT 22,
                username TEXT NOT NULL DEFAULT 'root',
                auth_type TEXT NOT NULL DEFAULT 'password',
                key_path TEXT NOT NULL DEFAULT '',
                ssh_key_id INTEGER,
                remember_secret INTEGER NOT NULL DEFAULT 1,
                connect_timeout_sec INTEGER NOT NULL DEFAULT 10,
                keepalive_sec INTEGER NOT NULL DEFAULT 30,
                poll_interval_sec INTEGER NOT NULL DEFAULT 10,
                max_backoff_sec INTEGER NOT NULL DEFAULT 60,
                auto_connect INTEGER NOT NULL DEFAULT 1,
                host_fingerprint TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                os_info TEXT NOT NULL DEFAULT '',
                has_docker INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );",
        )
        .unwrap();
        let db = Database {
            conn: Mutex::new(conn),
        };
        db.init_schema().unwrap();
        let list = db.list_servers().unwrap();
        assert!(list.is_empty());
    }

    #[test]
    fn test_gitea_accounts_crud_and_switch() {
        let db = Database::open_in_memory().expect("open memory db");
        let srv_id = db
            .upsert_server(&ServerInput {
                id: None,
                name: "Node".to_string(),
                group_name: "默认".to_string(),
                remark: String::new(),
                host: "127.0.0.1".to_string(),
                port: 22,
                username: "root".to_string(),
                auth_type: "password".to_string(),
                key_path: String::new(),
                ssh_key_id: None,
                secret: None,
                remember_secret: true,
                connect_timeout_sec: 10,
                keepalive_sec: 30,
                poll_interval_sec: 10,
                max_backoff_sec: 60,
                auto_connect: true,
                enabled: true,
                bt_panel_url: String::new(),
                bt_via_ssh_tunnel: true,
                bt_api_enabled: false,
                bt_api_key: None,
                gitea_enabled: true,
                gitea_url: "http://127.0.0.1:3000".to_string(),
                gitea_via_ssh_tunnel: true,
                gitea_deploy_hint: String::new(),
                gitea_token: None,
                rmq_enabled: false,
                rmq_url: String::new(),
                rmq_via_ssh_tunnel: true,
                rmq_username: String::new(),
                rmq_deploy_hint: String::new(),
                rmq_password: None,
            })
            .unwrap();

        let a1 = db
            .upsert_gitea_account(None, srv_id, "常用普通号", "qianxiaer", "", "q@qq.com", false, false)
            .unwrap();
        let a2 = db
            .upsert_gitea_account(None, srv_id, "管理员", "admin", "Admin", "a@qq.com", true, true)
            .unwrap();
        let list = db.list_gitea_accounts(srv_id).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, a2);
        assert!(list[0].is_active);

        db.set_active_gitea_account(srv_id, a1).unwrap();
        let active = db.get_active_gitea_account(srv_id).unwrap().unwrap();
        assert_eq!(active.username, "qianxiaer");

        db.delete_gitea_account(srv_id, a1).unwrap();
        let active2 = db.get_active_gitea_account(srv_id).unwrap().unwrap();
        assert_eq!(active2.id, a2);
    }

    #[test]
    fn test_ssh_keys_crud_and_server_binding() {
        let db = Database::open_in_memory().expect("open memory db");
        let srv_id = db
            .upsert_server(&ServerInput {
                id: None,
                name: "KeyNode".to_string(),
                group_name: "生产".to_string(),
                remark: String::new(),
                host: "10.0.0.1".to_string(),
                port: 22,
                username: "root".to_string(),
                auth_type: "password".to_string(),
                key_path: String::new(),
                ssh_key_id: None,
                secret: None,
                remember_secret: true,
                connect_timeout_sec: 10,
                keepalive_sec: 30,
                poll_interval_sec: 10,
                max_backoff_sec: 60,
                auto_connect: false,
                enabled: true,
                bt_panel_url: String::new(),
                bt_via_ssh_tunnel: true,
                bt_api_enabled: false,
                bt_api_key: None,
                gitea_enabled: false,
                gitea_url: String::new(),
                gitea_via_ssh_tunnel: true,
                gitea_deploy_hint: String::new(),
                gitea_token: None,
                rmq_enabled: false,
                rmq_url: String::new(),
                rmq_via_ssh_tunnel: true,
                rmq_username: String::new(),
                rmq_deploy_hint: String::new(),
                rmq_password: None,
            })
            .unwrap();

        let kid = db
            .insert_ssh_key(&SshKeyRecord {
                id: 0,
                name: "prod-ed25519".to_string(),
                group_name: "生产".to_string(),
                remark: "主站".to_string(),
                storage_mode: "vault".to_string(),
                algorithm: "ed25519".to_string(),
                key_bits: 256,
                fingerprint: "SHA256:abc123".to_string(),
                public_key: "ssh-ed25519 AAAAC3... test".to_string(),
                comment: "test".to_string(),
                file_path: String::new(),
                private_key_enc: "v1:nonce:ct".to_string(),
                has_passphrase: false,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        assert!(kid > 0);
        assert_eq!(db.list_ssh_keys().unwrap().len(), 1);
        assert!(db.find_ssh_key_by_fingerprint("SHA256:abc123").unwrap().is_some());

        db.update_server_ssh_key_auth(srv_id, kid).unwrap();
        let srv = db.get_server(srv_id).unwrap().unwrap();
        assert_eq!(srv.auth_type, "key");
        assert_eq!(srv.ssh_key_id, Some(kid));

        let bound = db.list_servers_by_ssh_key(kid).unwrap();
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].0, srv_id);

        let unbound = db.unbind_servers_from_ssh_key(kid).unwrap();
        assert_eq!(unbound, vec![srv_id]);
        assert!(db.get_server(srv_id).unwrap().unwrap().ssh_key_id.is_none());

        db.update_ssh_key_meta(kid, "prod-ed25519-renamed", "运维", "备注2", None).unwrap();
        assert_eq!(db.get_ssh_key(kid).unwrap().unwrap().name, "prod-ed25519-renamed");

        db.delete_ssh_key(kid).unwrap();
        assert!(db.get_ssh_key(kid).unwrap().is_none());
    }
}

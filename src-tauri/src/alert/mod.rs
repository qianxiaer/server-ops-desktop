pub mod notifier;

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::Utc;

use crate::models::{AlertEvent, AlertRule, MetricSample, ServerConfig};

#[derive(Debug, Default, Clone)]
struct RuleEvalState {
    hits: u32,
    is_firing: bool,
    last_notified_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EvalOutcome {
    None,
    Fire {
        metric_value: f64,
        message: String,
    },
    Resolve {
        metric_value: f64,
        message: String,
    },
}

/// 告警状态机：负责连续命中防抖、冷却静默期和恢复判定。
pub struct AlertEvaluator {
    states: Mutex<HashMap<(i64, i64), RuleEvalState>>,
}

impl AlertEvaluator {
    pub fn new() -> Self {
        Self {
            states: Mutex::new(HashMap::new()),
        }
    }

    pub fn evaluate_sample(
        &self,
        rule: &AlertRule,
        server: &ServerConfig,
        sample: Option<&MetricSample>,
        online: bool,
        now_ts: i64,
    ) -> EvalOutcome {
        if !rule.enabled {
            return EvalOutcome::None;
        }
        if let Some(target_id) = rule.server_id {
            if target_id != server.id {
                return EvalOutcome::None;
            }
        }

        let (breached, val, desc) = match rule.metric_type.as_str() {
            "offline" => {
                if !online {
                    (true, 1.0, format!("节点 {} ({}) 离线或不可达", server.name, server.host))
                } else {
                    (false, 0.0, format!("节点 {} ({}) 已恢复在线", server.name, server.host))
                }
            }
            "cpu" => {
                let Some(s) = sample else { return EvalOutcome::None; };
                if !s.online { return EvalOutcome::None; }
                let b = s.cpu_pct >= rule.threshold;
                (
                    b,
                    s.cpu_pct,
                    format!(
                        "节点 {} CPU 使用率 {:.1}% (阈值 {:.1}%)",
                        server.name, s.cpu_pct, rule.threshold
                    ),
                )
            }
            "mem" => {
                let Some(s) = sample else { return EvalOutcome::None; };
                if !s.online { return EvalOutcome::None; }
                let b = s.mem_pct >= rule.threshold;
                (
                    b,
                    s.mem_pct,
                    format!(
                        "节点 {} 内存使用率 {:.1}% (阈值 {:.1}%)",
                        server.name, s.mem_pct, rule.threshold
                    ),
                )
            }
            "disk" => {
                let Some(s) = sample else { return EvalOutcome::None; };
                if !s.online { return EvalOutcome::None; }
                let b = s.disk_max_pct >= rule.threshold;
                (
                    b,
                    s.disk_max_pct,
                    format!(
                        "节点 {} 最大磁盘占用 {:.1}% (阈值 {:.1}%)",
                        server.name, s.disk_max_pct, rule.threshold
                    ),
                )
            }
            _ => return EvalOutcome::None,
        };

        let mut map = match self.states.lock() {
            Ok(g) => g,
            Err(_) => return EvalOutcome::None,
        };
        let state = map.entry((rule.id, server.id)).or_default();

        if breached {
            state.hits = state.hits.saturating_add(1);
            if state.hits >= rule.consecutive_hits.max(1) {
                let cooled_down = now_ts - state.last_notified_at >= rule.cooldown_sec as i64;
                if !state.is_firing || cooled_down {
                    state.is_firing = true;
                    state.last_notified_at = now_ts;
                    return EvalOutcome::Fire {
                        metric_value: val,
                        message: desc,
                    };
                }
            }
            EvalOutcome::None
        } else {
            state.hits = 0;
            if state.is_firing {
                state.is_firing = false;
                if rule.notify_recovery {
                    return EvalOutcome::Resolve {
                        metric_value: val,
                        message: format!("[已恢复] {}", desc),
                    };
                }
            }
            EvalOutcome::None
        }
    }

    pub fn build_event(
        rule: &AlertRule,
        server: &ServerConfig,
        state: &str,
        metric_value: f64,
        message: String,
        notified_status: String,
        auto_heal_output: String,
    ) -> AlertEvent {
        let now = Utc::now().timestamp();
        AlertEvent {
            id: 0,
            rule_id: rule.id,
            server_id: server.id,
            server_name: server.name.clone(),
            rule_name: rule.name.clone(),
            state: state.to_string(),
            metric_type: rule.metric_type.clone(),
            metric_value,
            threshold: rule.threshold,
            message,
            notified_status,
            auto_heal_output,
            triggered_at: now,
            resolved_at: if state == "resolved" { Some(now) } else { None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_server() -> ServerConfig {
        ServerConfig {
            id: 1,
            name: "Node1".to_string(),
            group_name: "默认".to_string(),
            remark: "".to_string(),
            host: "127.0.0.1".to_string(),
            port: 22,
            username: "root".to_string(),
            auth_type: "password".to_string(),
            key_path: "".to_string(),
            ssh_key_id: None,
            ssh_key_name: "".to_string(),
            remember_secret: true,
            has_saved_secret: false,
            connect_timeout_sec: 10,
            keepalive_sec: 30,
            poll_interval_sec: 10,
            max_backoff_sec: 60,
            auto_connect: true,
            host_fingerprint: "".to_string(),
            enabled: true,
            os_info: "".to_string(),
            has_docker: false,
            bt_panel_url: "".to_string(),
            bt_via_ssh_tunnel: true,
            bt_api_enabled: false,
            has_saved_bt_key: false,
            rmq_enabled: false,
            rmq_url: "".to_string(),
            rmq_via_ssh_tunnel: true,
            rmq_username: "".to_string(),
            rmq_deploy_hint: "".to_string(),
            has_saved_rmq_password: false,
            tags: vec![],
            sort_order: 0,
            enabled_menus: None,
            proxy_mode: "direct".to_string(),
            proxy_url: "".to_string(),
            proxy_username: "".to_string(),
            has_saved_proxy_password: false,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn dummy_rule() -> AlertRule {
        AlertRule {
            id: 10,
            server_id: None,
            name: "CPU 告警".to_string(),
            metric_type: "cpu".to_string(),
            threshold: 80.0,
            consecutive_hits: 2,
            cooldown_sec: 60,
            channel_ids: vec![],
            notify_recovery: true,
            auto_heal_enabled: false,
            auto_heal_cmd: "".to_string(),
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn dummy_sample(cpu: f64) -> MetricSample {
        MetricSample {
            id: 0,
            server_id: 1,
            ts: 100,
            online: true,
            cpu_pct: cpu,
            load_1m: 0.0,
            load_5m: 0.0,
            load_15m: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            mem_pct: 20.0,
            swap_used_bytes: 0,
            swap_total_bytes: 0,
            disk_max_pct: 20.0,
            disks: vec![],
            net_rx_bps: 0,
            net_tx_bps: 0,
            uptime_sec: 100,
        }
    }

    #[test]
    fn test_consecutive_hits_cooldown_and_recovery() {
        let eval = AlertEvaluator::new();
        let srv = dummy_server();
        let rule = dummy_rule();
        let high = dummy_sample(90.0);
        let normal = dummy_sample(30.0);

        // 第 1 次超阈值：未达到 consecutive_hits=2
        assert_eq!(
            eval.evaluate_sample(&rule, &srv, Some(&high), true, 1000),
            EvalOutcome::None
        );
        // 第 2 次超阈值：触发 Fire
        assert!(matches!(
            eval.evaluate_sample(&rule, &srv, Some(&high), true, 1010),
            EvalOutcome::Fire { .. }
        ));
        // 冷却期内第 3 次：抑制
        assert_eq!(
            eval.evaluate_sample(&rule, &srv, Some(&high), true, 1020),
            EvalOutcome::None
        );
        // 超过冷却期(60s)：再次触发
        assert!(matches!(
            eval.evaluate_sample(&rule, &srv, Some(&high), true, 1080),
            EvalOutcome::Fire { .. }
        ));
        // 恢复正常：触发 Resolve
        assert!(matches!(
            eval.evaluate_sample(&rule, &srv, Some(&normal), true, 1090),
            EvalOutcome::Resolve { .. }
        ));
    }
}

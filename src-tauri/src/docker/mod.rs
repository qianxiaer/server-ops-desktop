//! Docker 管理：通过 SSH 调用远端 docker CLI（--format '{{json .}}'），零侵入、不暴露 Docker API。

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::models::{
    CommandExecResult, DockerComposeProject, DockerContainerInfo, DockerDiskUsage,
    DockerImageInfo, DockerNetworkInfo, DockerOverview, DockerVolumeInfo,
};
use crate::monitor::AppState;
use crate::ops::validate_identifier;
use crate::run_ssh_ops_with_timeout;
use crate::terminal::shell_quote_posix;

const NO_DOCKER_MARK: &str = "__NO_DOCKER__";
const DOCKER_GUARD: &str =
    "if ! command -v docker >/dev/null 2>&1; then echo __NO_DOCKER__; exit 0; fi; ";
const BUILTIN_NETWORKS: [&str; 3] = ["bridge", "host", "none"];

const TIMEOUT_LIST: u64 = 30;
const TIMEOUT_ACTION: u64 = 90;
const TIMEOUT_LONG: u64 = 180;

// ───────────────────────── 校验与错误提示 ─────────────────────────

/// 镜像引用校验：仓库/标签/摘要/ID，仅允许安全字符。
pub fn validate_image_ref(r: &str) -> Result<(), String> {
    if r.is_empty() || r.len() > 256 || r.starts_with('-') {
        return Err(format!("无效的镜像引用: {}", r));
    }
    let ok = r
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | ':' | '_' | '@' | '-'));
    if !ok {
        return Err(format!("镜像引用包含非法字符: {}", r));
    }
    Ok(())
}

pub fn validate_compose_project(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 128 || name.starts_with('-') {
        return Err("无效的 Compose 项目名".to_string());
    }
    let ok = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(format!("Compose 项目名包含非法字符: {}", name));
    }
    Ok(())
}

fn validate_remote_path(p: &str) -> Result<(), String> {
    if p.is_empty() || p.len() > 1024 || !p.starts_with('/') {
        return Err(format!("无效的远端路径: {}", p));
    }
    if p.chars().any(|c| c.is_control()) {
        return Err("远端路径包含控制字符".to_string());
    }
    Ok(())
}

fn validate_since(since: &str) -> Result<(), String> {
    if since.is_empty() {
        return Ok(());
    }
    let (num, unit) = since.split_at(since.len() - 1);
    let ok = !num.is_empty()
        && num.len() <= 5
        && num.chars().all(|c| c.is_ascii_digit())
        && matches!(unit, "s" | "m" | "h" | "d");
    if !ok {
        return Err("时间范围格式应为数字+单位，如 30m / 2h / 1d".to_string());
    }
    Ok(())
}

/// 识别常见 Docker 故障并给出中文原因。
pub fn docker_error_hint(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if text.contains(NO_DOCKER_MARK)
        || lower.contains("docker: command not found")
        || lower.contains("docker: not found")
    {
        return Some("目标服务器未安装 Docker（未找到 docker 命令）".to_string());
    }
    if lower.contains("permission denied") && lower.contains("docker") {
        return Some(
            "当前 SSH 账号无权访问 Docker（/var/run/docker.sock）：请改用 root 登录，或将该用户加入 docker 组".to_string(),
        );
    }
    if lower.contains("cannot connect to the docker daemon") {
        return Some("Docker 服务未运行：请在服务器执行 systemctl start docker".to_string());
    }
    None
}

/// 仅检查非 JSON 行中的错误特征，避免容器名等数据误判。
fn ensure_list_ok(raw: &str) -> Result<(), String> {
    let noise: String = raw
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('{') && !t.starts_with('[')
        })
        .collect::<Vec<_>>()
        .join("\n");
    match docker_error_hint(&noise) {
        Some(h) => Err(h),
        None => Ok(()),
    }
}

fn ensure_exec_ok(res: &CommandExecResult) -> Result<(), String> {
    let combined = format!("{}\n{}", res.stdout, res.stderr);
    if let Some(h) = docker_error_hint(&combined) {
        return Err(h);
    }
    if res.exit_code != 0 {
        let snippet: String = combined.trim().chars().take(500).collect();
        return Err(format!("Docker 命令执行失败 (exit {}): {}", res.exit_code, snippet));
    }
    Ok(())
}

// ───────────────────────── JSON 解析工具 ─────────────────────────

fn jstr(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn json_lines(raw: &str) -> Vec<Value> {
    raw.lines()
        .filter_map(|l| {
            let t = l.trim();
            if t.starts_with('{') {
                serde_json::from_str::<Value>(t).ok()
            } else {
                None
            }
        })
        .collect()
}

fn parse_pct(s: &str) -> Option<f64> {
    s.trim().trim_end_matches('%').trim().parse::<f64>().ok()
}

fn split_section<'a>(raw: &'a str, marker: &str) -> (&'a str, &'a str) {
    match raw.find(marker) {
        Some(idx) => (&raw[..idx], &raw[idx + marker.len()..]),
        None => (raw, ""),
    }
}

fn label_value(labels: &str, key: &str) -> String {
    let prefix = format!("{}=", key);
    labels
        .split(',')
        .find_map(|kv| kv.strip_prefix(prefix.as_str()).map(|v| v.to_string()))
        .unwrap_or_default()
}

// ───────────────────────── 解析函数（可单测） ─────────────────────────

pub fn parse_overview(raw: &str) -> DockerOverview {
    let mut ov = DockerOverview::default();
    if raw.contains(NO_DOCKER_MARK) {
        ov.error = "目标服务器未安装 Docker（未找到 docker 命令）".to_string();
        return ov;
    }
    let (info_part, rest) = split_section(raw, "__DF__");
    let (df_part, compose_part) = split_section(rest, "__COMPOSE__");

    let info_line = info_part
        .lines()
        .map(str::trim)
        .find(|l| l.split('|').count() == 6);
    match info_line {
        Some(line) => {
            let f: Vec<&str> = line.split('|').collect();
            ov.available = true;
            ov.server_version = f[0].to_string();
            ov.containers_total = f[1].parse().unwrap_or(0);
            ov.containers_running = f[2].parse().unwrap_or(0);
            ov.containers_paused = f[3].parse().unwrap_or(0);
            ov.containers_stopped = f[4].parse().unwrap_or(0);
            ov.images = f[5].parse().unwrap_or(0);
        }
        None => {
            ov.error = docker_error_hint(info_part).unwrap_or_else(|| {
                let s: String = info_part.trim().chars().take(300).collect();
                if s.is_empty() {
                    "读取 docker info 失败".to_string()
                } else {
                    s
                }
            });
            return ov;
        }
    }

    ov.disk = json_lines(df_part)
        .iter()
        .map(|v| DockerDiskUsage {
            type_name: jstr(v, "Type"),
            total_count: jstr(v, "TotalCount"),
            active: jstr(v, "Active"),
            size: jstr(v, "Size"),
            reclaimable: jstr(v, "Reclaimable"),
        })
        .collect();

    ov.compose_version = compose_part
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    ov
}

pub fn parse_containers(ps_raw: &str, stats_raw: &str) -> Vec<DockerContainerInfo> {
    let stats: Vec<Value> = json_lines(stats_raw);
    let mut by_name: HashMap<String, &Value> = HashMap::new();
    for s in &stats {
        let name = jstr(s, "Name");
        if !name.is_empty() {
            by_name.insert(name, s);
        }
    }

    json_lines(ps_raw)
        .iter()
        .map(|v| {
            let id = jstr(v, "ID");
            let name = jstr(v, "Names")
                .split(',')
                .next()
                .unwrap_or("")
                .to_string();
            let labels = jstr(v, "Labels");
            let mut info = DockerContainerInfo {
                id: id.clone(),
                name: name.clone(),
                image: jstr(v, "Image"),
                command: jstr(v, "Command").trim_matches('"').to_string(),
                created_at: jstr(v, "CreatedAt"),
                running_for: jstr(v, "RunningFor"),
                state: jstr(v, "State"),
                status: jstr(v, "Status"),
                ports: jstr(v, "Ports"),
                networks: jstr(v, "Networks"),
                mounts: jstr(v, "Mounts"),
                compose_project: label_value(&labels, "com.docker.compose.project"),
                compose_service: label_value(&labels, "com.docker.compose.service"),
                ..Default::default()
            };

            let stat = by_name.get(&name).copied().or_else(|| {
                stats.iter().find(|s| {
                    let sid = jstr(s, "ID");
                    !sid.is_empty() && !id.is_empty() && (sid.starts_with(&id) || id.starts_with(&sid))
                })
            });
            if let Some(s) = stat {
                info.cpu_pct = parse_pct(&jstr(s, "CPUPerc"));
                info.mem_pct = parse_pct(&jstr(s, "MemPerc"));
                info.mem_usage = jstr(s, "MemUsage");
                info.net_io = jstr(s, "NetIO");
                info.block_io = jstr(s, "BlockIO");
                info.pids = jstr(s, "PIDs");
            }
            info
        })
        .collect()
}

pub fn parse_images(images_raw: &str, used_ids_raw: &str) -> Vec<DockerImageInfo> {
    let used: Vec<String> = used_ids_raw
        .lines()
        .map(|l| l.trim().trim_start_matches("sha256:").to_string())
        .filter(|l| !l.is_empty())
        .collect();

    json_lines(images_raw)
        .iter()
        .map(|v| {
            let id = jstr(v, "ID");
            let short = id.trim_start_matches("sha256:").to_string();
            let repository = jstr(v, "Repository");
            let tag = jstr(v, "Tag");
            DockerImageInfo {
                in_use: !short.is_empty() && used.iter().any(|u| u.starts_with(&short)),
                dangling: repository == "<none>" && tag == "<none>",
                id,
                repository,
                tag,
                size: jstr(v, "Size"),
                created_since: jstr(v, "CreatedSince"),
                created_at: jstr(v, "CreatedAt"),
            }
        })
        .collect()
}

fn parent_dir(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".to_string(),
        Some(idx) => path[..idx].to_string(),
        None => String::new(),
    }
}

pub fn parse_compose(ls_raw: &str, labels_raw: &str) -> Vec<DockerComposeProject> {
    let mut map: HashMap<String, DockerComposeProject> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    // 1) 基于容器标签汇总（兼容 docker-compose v1 与未启动的项目）
    for line in labels_raw.lines() {
        let parts: Vec<&str> = line.trim().splitn(4, '|').collect();
        if parts.len() < 4 || parts[0].trim().is_empty() {
            continue;
        }
        let name = parts[0].trim().to_string();
        let entry = map.entry(name.clone()).or_insert_with(|| {
            order.push(name.clone());
            DockerComposeProject {
                name: name.clone(),
                ..Default::default()
            }
        });
        entry.total += 1;
        if parts[3].trim() == "running" {
            entry.running += 1;
        }
        if entry.config_files.is_empty() && !parts[1].trim().is_empty() {
            entry.config_files = parts[1]
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if entry.working_dir.is_empty() && !parts[2].trim().is_empty() {
            entry.working_dir = parts[2].trim().to_string();
        }
    }

    // 2) 合并 docker compose ls 结果（权威状态）
    let ls_trim = ls_raw.trim();
    if ls_trim.starts_with('[') {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(ls_trim) {
            for v in arr {
                let name = jstr(&v, "Name");
                if name.is_empty() {
                    continue;
                }
                let entry = map.entry(name.clone()).or_insert_with(|| {
                    order.push(name.clone());
                    DockerComposeProject {
                        name: name.clone(),
                        ..Default::default()
                    }
                });
                entry.status = jstr(&v, "Status");
                let files: Vec<String> = jstr(&v, "ConfigFiles")
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !files.is_empty() {
                    entry.config_files = files;
                }
            }
        }
    }

    order
        .into_iter()
        .filter_map(|n| map.remove(&n))
        .map(|mut p| {
            if p.working_dir.is_empty() {
                if let Some(first) = p.config_files.first() {
                    p.working_dir = parent_dir(first);
                }
            }
            if p.status.is_empty() {
                p.status = if p.running > 0 {
                    format!("running({}/{})", p.running, p.total)
                } else {
                    format!("exited({})", p.total)
                };
            }
            p
        })
        .collect()
}

pub fn parse_networks(raw: &str) -> Vec<DockerNetworkInfo> {
    json_lines(raw)
        .iter()
        .map(|v| {
            let name = jstr(v, "Name");
            DockerNetworkInfo {
                builtin: BUILTIN_NETWORKS.contains(&name.as_str()),
                id: jstr(v, "ID"),
                name,
                driver: jstr(v, "Driver"),
                scope: jstr(v, "Scope"),
                created_at: jstr(v, "CreatedAt"),
            }
        })
        .collect()
}

pub fn parse_volumes(raw: &str, mounts_raw: &str) -> Vec<DockerVolumeInfo> {
    let used: HashSet<String> = mounts_raw
        .lines()
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    json_lines(raw)
        .iter()
        .map(|v| {
            let name = jstr(v, "Name");
            DockerVolumeInfo {
                in_use: used.contains(&name),
                anonymous: name.len() == 64 && name.chars().all(|c| c.is_ascii_hexdigit()),
                name,
                driver: jstr(v, "Driver"),
                mountpoint: jstr(v, "Mountpoint"),
            }
        })
        .collect()
}

pub fn compose_action_args(action: &str) -> Result<&'static str, String> {
    match action {
        "up" => Ok("up -d"),
        "down" => Ok("down"),
        "restart" => Ok("restart"),
        "stop" => Ok("stop"),
        "start" => Ok("start"),
        "pull" => Ok("pull"),
        "ps" => Ok("ps"),
        _ => Err(format!("不支持的 Compose 操作: {}", action)),
    }
}

/// 构造 Compose 命令（自动兼容 docker compose v2 与 docker-compose v1）。
pub fn build_compose_command(
    project: &str,
    config_files: &[String],
    working_dir: &str,
    action: &str,
) -> Result<String, String> {
    validate_compose_project(project)?;
    let args = compose_action_args(action)?;
    for f in config_files {
        validate_remote_path(f)?;
    }
    let wd = if working_dir.trim().is_empty() {
        config_files.first().map(|f| parent_dir(f)).unwrap_or_default()
    } else {
        working_dir.trim().to_string()
    };
    if wd.is_empty() {
        return Err("缺少 Compose 项目目录或配置文件路径".to_string());
    }
    validate_remote_path(&wd)?;

    let mut cmd = String::from(
        "if docker compose version >/dev/null 2>&1; then DC='docker compose'; else DC='docker-compose'; fi; ",
    );
    cmd.push_str(&format!("cd {} && $DC -p {}", shell_quote_posix(&wd), shell_quote_posix(project)));
    for f in config_files {
        cmd.push_str(&format!(" -f {}", shell_quote_posix(f)));
    }
    cmd.push(' ');
    cmd.push_str(args);
    Ok(cmd)
}

pub fn container_action_verb(action: &str) -> Result<&'static str, String> {
    match action {
        "start" => Ok("start"),
        "stop" => Ok("stop"),
        "restart" => Ok("restart"),
        "pause" => Ok("pause"),
        "unpause" => Ok("unpause"),
        "kill" => Ok("kill"),
        _ => Err(format!("不支持的容器操作: {}", action)),
    }
}

fn validate_ids(ids: &[String], kind: &str) -> Result<(), String> {
    if ids.is_empty() {
        return Err(format!("请至少选择一个{}", kind));
    }
    if ids.len() > 100 {
        return Err(format!("单次最多操作 100 个{}", kind));
    }
    for id in ids {
        validate_identifier(id, kind)?;
    }
    Ok(())
}

// ───────────────────────── 业务入口 ─────────────────────────

async fn exec(
    state: &AppState,
    server_id: i64,
    cmd: &str,
    audit: bool,
    timeout: u64,
) -> Result<CommandExecResult, String> {
    run_ssh_ops_with_timeout(state, server_id, cmd, "docker", audit, timeout).await
}

pub async fn overview(state: &AppState, server_id: i64) -> Result<DockerOverview, String> {
    let cmd = format!(
        "{}docker info --format '{}' 2>&1; echo __DF__; docker system df --format '{}' 2>/dev/null; echo __COMPOSE__; (docker compose version --short 2>/dev/null || docker-compose version --short 2>/dev/null || true)",
        DOCKER_GUARD,
        "{{.ServerVersion}}|{{.Containers}}|{{.ContainersRunning}}|{{.ContainersPaused}}|{{.ContainersStopped}}|{{.Images}}",
        "{{json .}}"
    );
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    Ok(parse_overview(&res.stdout))
}

pub async fn list_containers(
    state: &AppState,
    server_id: i64,
    include_stats: bool,
) -> Result<Vec<DockerContainerInfo>, String> {
    let mut cmd = format!("{}docker ps -a --format '{{{{json .}}}}' 2>&1", DOCKER_GUARD);
    if include_stats {
        cmd.push_str("; echo __STATS__; docker stats --no-stream --format '{{json .}}' 2>/dev/null");
    }
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    let (ps_part, stats_part) = split_section(&res.stdout, "__STATS__");
    ensure_list_ok(ps_part)?;
    Ok(parse_containers(ps_part, stats_part))
}

pub async fn container_action(
    state: &AppState,
    server_id: i64,
    action: &str,
    ids: &[String],
) -> Result<CommandExecResult, String> {
    let verb = container_action_verb(action)?;
    validate_ids(ids, "容器")?;
    let cmd = format!("docker {} {} 2>&1", verb, ids.join(" "));
    let res = exec(state, server_id, &cmd, true, TIMEOUT_ACTION).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub async fn remove_containers(
    state: &AppState,
    server_id: i64,
    ids: &[String],
    force: bool,
    remove_volumes: bool,
) -> Result<CommandExecResult, String> {
    validate_ids(ids, "容器")?;
    let mut flags = String::new();
    if force {
        flags.push_str(" -f");
    }
    if remove_volumes {
        flags.push_str(" -v");
    }
    let cmd = format!("docker rm{} {} 2>&1", flags, ids.join(" "));
    let res = exec(state, server_id, &cmd, true, TIMEOUT_ACTION).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub async fn inspect(state: &AppState, server_id: i64, id: &str) -> Result<Value, String> {
    validate_identifier(id, "容器")?;
    let cmd = format!("docker inspect {} 2>&1", id);
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    ensure_exec_ok(&res)?;
    let parsed: Value = serde_json::from_str(res.stdout.trim())
        .map_err(|e| format!("解析 docker inspect 输出失败: {}", e))?;
    match parsed {
        Value::Array(mut arr) if !arr.is_empty() => Ok(arr.remove(0)),
        other => Ok(other),
    }
}

pub async fn logs(
    state: &AppState,
    server_id: i64,
    id: &str,
    lines: u32,
    since: &str,
    timestamps: bool,
) -> Result<CommandExecResult, String> {
    validate_identifier(id, "容器")?;
    let since = since.trim();
    validate_since(since)?;
    let mut cmd = format!("docker logs --tail {}", lines.clamp(10, 5000));
    if !since.is_empty() {
        cmd.push_str(&format!(" --since {}", since));
    }
    if timestamps {
        cmd.push_str(" -t");
    }
    cmd.push_str(&format!(" {} 2>&1", id));
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    if res.exit_code != 0 {
        ensure_exec_ok(&res)?;
    }
    Ok(res)
}

pub async fn list_images(state: &AppState, server_id: i64) -> Result<Vec<DockerImageInfo>, String> {
    let cmd = format!(
        "{}docker images --format '{}' 2>&1; echo __USED__; docker ps -aq --no-trunc 2>/dev/null | xargs -r docker inspect --format '{}' 2>/dev/null",
        DOCKER_GUARD, "{{json .}}", "{{.Image}}"
    );
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    let (img_part, used_part) = split_section(&res.stdout, "__USED__");
    ensure_list_ok(img_part)?;
    Ok(parse_images(img_part, used_part))
}

pub async fn remove_images(
    state: &AppState,
    server_id: i64,
    refs: &[String],
    force: bool,
) -> Result<CommandExecResult, String> {
    if refs.is_empty() {
        return Err("请至少选择一个镜像".to_string());
    }
    for r in refs {
        validate_image_ref(r)?;
    }
    let cmd = format!(
        "docker rmi{} {} 2>&1",
        if force { " -f" } else { "" },
        refs.join(" ")
    );
    let res = exec(state, server_id, &cmd, true, TIMEOUT_ACTION).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub fn prune_command(kind: &str) -> Result<&'static str, String> {
    match kind {
        "images" => Ok("docker image prune -f 2>&1"),
        "containers" => Ok("docker container prune -f 2>&1"),
        "networks" => Ok("docker network prune -f 2>&1"),
        "volumes" => Ok("docker volume prune -f 2>&1"),
        "build_cache" => Ok("docker builder prune -f 2>&1"),
        _ => Err(format!("不支持的清理类型: {}", kind)),
    }
}

pub async fn prune(state: &AppState, server_id: i64, kind: &str) -> Result<CommandExecResult, String> {
    let cmd = prune_command(kind)?;
    let res = exec(state, server_id, cmd, true, TIMEOUT_LONG).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub async fn list_compose(state: &AppState, server_id: i64) -> Result<Vec<DockerComposeProject>, String> {
    let label_fmt = "{{.Label \"com.docker.compose.project\"}}|{{.Label \"com.docker.compose.project.config_files\"}}|{{.Label \"com.docker.compose.project.working_dir\"}}|{{.State}}";
    let cmd = format!(
        "{}(docker compose ls -a --format json 2>/dev/null || true); echo __LABELS__; docker ps -a --format '{}' 2>&1",
        DOCKER_GUARD, label_fmt
    );
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    let (ls_part, label_part) = split_section(&res.stdout, "__LABELS__");
    if let Some(h) = docker_error_hint(&format!("{}{}", ls_part, label_part)) {
        return Err(h);
    }
    Ok(parse_compose(ls_part, label_part))
}

pub async fn compose_action(
    state: &AppState,
    server_id: i64,
    project: &str,
    config_files: &[String],
    working_dir: &str,
    action: &str,
) -> Result<CommandExecResult, String> {
    let cmd = format!(
        "{} 2>&1",
        build_compose_command(project, config_files, working_dir, action)?
    );
    let res = exec(state, server_id, &cmd, action != "ps", TIMEOUT_LONG).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub async fn list_networks(state: &AppState, server_id: i64) -> Result<Vec<DockerNetworkInfo>, String> {
    let cmd = format!("{}docker network ls --format '{{{{json .}}}}' 2>&1", DOCKER_GUARD);
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    ensure_list_ok(&res.stdout)?;
    Ok(parse_networks(&res.stdout))
}

pub async fn remove_networks(
    state: &AppState,
    server_id: i64,
    names: &[String],
) -> Result<CommandExecResult, String> {
    validate_ids(names, "网络")?;
    if let Some(b) = names.iter().find(|n| BUILTIN_NETWORKS.contains(&n.as_str())) {
        return Err(format!("内置网络 {} 不允许删除", b));
    }
    let cmd = format!("docker network rm {} 2>&1", names.join(" "));
    let res = exec(state, server_id, &cmd, true, TIMEOUT_ACTION).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

pub async fn list_volumes(state: &AppState, server_id: i64) -> Result<Vec<DockerVolumeInfo>, String> {
    let cmd = format!(
        "{}docker volume ls --format '{}' 2>&1; echo __MOUNTS__; docker ps -a --no-trunc --format '{}' 2>/dev/null",
        DOCKER_GUARD, "{{json .}}", "{{.Mounts}}"
    );
    let res = exec(state, server_id, &cmd, false, TIMEOUT_LIST).await?;
    let (vol_part, mounts_part) = split_section(&res.stdout, "__MOUNTS__");
    ensure_list_ok(vol_part)?;
    Ok(parse_volumes(vol_part, mounts_part))
}

pub async fn remove_volumes(
    state: &AppState,
    server_id: i64,
    names: &[String],
) -> Result<CommandExecResult, String> {
    validate_ids(names, "数据卷")?;
    let cmd = format!("docker volume rm {} 2>&1", names.join(" "));
    let res = exec(state, server_id, &cmd, true, TIMEOUT_ACTION).await?;
    ensure_exec_ok(&res)?;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_overview_ok_and_missing() {
        let raw = "24.0.7|5|3|0|2|8\n__DF__\n{\"Active\":\"3\",\"Reclaimable\":\"1.2GB (40%)\",\"Size\":\"3GB\",\"TotalCount\":\"8\",\"Type\":\"Images\"}\n__COMPOSE__\n2.21.0\n";
        let ov = parse_overview(raw);
        assert!(ov.available);
        assert_eq!(ov.server_version, "24.0.7");
        assert_eq!(ov.containers_running, 3);
        assert_eq!(ov.images, 8);
        assert_eq!(ov.disk.len(), 1);
        assert_eq!(ov.disk[0].type_name, "Images");
        assert_eq!(ov.compose_version, "2.21.0");

        let missing = parse_overview("__NO_DOCKER__\n");
        assert!(!missing.available);
        assert!(missing.error.contains("未安装"));

        let denied = parse_overview("permission denied while trying to connect to the Docker daemon socket\n__DF__\n__COMPOSE__\n");
        assert!(!denied.available);
        assert!(denied.error.contains("docker 组"));
    }

    #[test]
    fn test_parse_containers_with_stats() {
        let ps = r#"{"Command":"\"nginx -g 'daemon off;'\"","CreatedAt":"2026-12-01","ID":"abc123def456","Image":"nginx:latest","Labels":"com.docker.compose.project=web,com.docker.compose.service=nginx,maintainer=x","Mounts":"web_data","Names":"web-nginx-1","Networks":"web_default","Ports":"0.0.0.0:80->80/tcp","RunningFor":"2 days ago","State":"running","Status":"Up 2 days"}
{"ID":"999888777666","Image":"redis:7","Labels":"","Names":"redis","State":"exited","Status":"Exited (0) 1 hour ago"}"#;
        let stats = r#"{"BlockIO":"1MB / 0B","CPUPerc":"1.25%","ID":"abc123def456","MemPerc":"2.50%","MemUsage":"20MiB / 1.9GiB","Name":"web-nginx-1","NetIO":"1kB / 2kB","PIDs":"3"}"#;
        let list = parse_containers(ps, stats);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].compose_project, "web");
        assert_eq!(list[0].compose_service, "nginx");
        assert_eq!(list[0].cpu_pct, Some(1.25));
        assert_eq!(list[0].mem_usage, "20MiB / 1.9GiB");
        assert_eq!(list[1].cpu_pct, None);
        assert_eq!(list[1].state, "exited");
    }

    #[test]
    fn test_parse_images_in_use_and_dangling() {
        let images = r#"{"ID":"a1b2c3d4e5f6","Repository":"nginx","Tag":"latest","Size":"187MB","CreatedSince":"2 weeks ago"}
{"ID":"0f0f0f0f0f0f","Repository":"<none>","Tag":"<none>","Size":"50MB","CreatedSince":"3 weeks ago"}"#;
        let used = "sha256:a1b2c3d4e5f6aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
        let list = parse_images(images, used);
        assert!(list[0].in_use);
        assert!(!list[0].dangling);
        assert!(!list[1].in_use);
        assert!(list[1].dangling);
    }

    #[test]
    fn test_parse_compose_merge_labels_and_ls() {
        let ls = r#"[{"Name":"web","Status":"running(2)","ConfigFiles":"/opt/web/docker-compose.yml"}]"#;
        let labels = "web|/opt/web/docker-compose.yml|/opt/web|running\nweb|/opt/web/docker-compose.yml|/opt/web|running\napi|/srv/api/compose.yaml||exited\n|||running\n";
        let list = parse_compose(ls, labels);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "web");
        assert_eq!(list[0].status, "running(2)");
        assert_eq!(list[0].running, 2);
        assert_eq!(list[1].name, "api");
        assert_eq!(list[1].working_dir, "/srv/api");
        assert_eq!(list[1].status, "exited(1)");
    }

    #[test]
    fn test_networks_and_volumes() {
        let nets = "{\"ID\":\"1\",\"Name\":\"bridge\",\"Driver\":\"bridge\",\"Scope\":\"local\"}\n{\"ID\":\"2\",\"Name\":\"web_default\",\"Driver\":\"bridge\",\"Scope\":\"local\"}";
        let n = parse_networks(nets);
        assert!(n[0].builtin);
        assert!(!n[1].builtin);

        let anon = "a".repeat(64);
        let vols = format!(
            "{{\"Name\":\"web_data\",\"Driver\":\"local\",\"Mountpoint\":\"/var/lib/docker/volumes/web_data/_data\"}}\n{{\"Name\":\"{}\",\"Driver\":\"local\"}}",
            anon
        );
        let v = parse_volumes(&vols, "web_data,/etc/localtime\n");
        assert!(v[0].in_use);
        assert!(!v[0].anonymous);
        assert!(!v[1].in_use);
        assert!(v[1].anonymous);
    }

    #[test]
    fn test_validation_and_whitelists() {
        assert!(validate_image_ref("registry.cn-hangzhou.aliyuncs.com/ns/app:1.0").is_ok());
        assert!(validate_image_ref("nginx@sha256:abc").is_ok());
        assert!(validate_image_ref("nginx; rm -rf /").is_err());
        assert!(validate_image_ref("-rf").is_err());
        assert!(validate_compose_project("my_web-01").is_ok());
        assert!(validate_compose_project("web$(id)").is_err());
        assert!(validate_since("30m").is_ok());
        assert!(validate_since("").is_ok());
        assert!(validate_since("1y").is_err());
        assert!(validate_since("10; ls").is_err());
        assert!(container_action_verb("restart").is_ok());
        assert!(container_action_verb("exec").is_err());
        assert!(prune_command("volumes").is_ok());
        assert!(prune_command("system -a").is_err());
        assert!(validate_ids(&["web-1".to_string()], "容器").is_ok());
        assert!(validate_ids(&["a b".to_string()], "容器").is_err());
        assert!(validate_ids(&[], "容器").is_err());
    }

    #[test]
    fn test_build_compose_command() {
        let cmd = build_compose_command(
            "web",
            &["/opt/my web/docker-compose.yml".to_string()],
            "",
            "up",
        )
        .unwrap();
        assert!(cmd.contains("cd '/opt/my web' && $DC -p 'web' -f '/opt/my web/docker-compose.yml' up -d"));
        assert!(build_compose_command("web", &[], "", "up").is_err());
        assert!(build_compose_command("web", &[], "/opt/web", "rm -rf").is_err());
        assert!(build_compose_command("web", &["relative.yml".to_string()], "/opt", "up").is_err());
        let down = build_compose_command("web", &[], "/opt/web", "down").unwrap();
        assert!(down.ends_with("$DC -p 'web' down"));
    }
}

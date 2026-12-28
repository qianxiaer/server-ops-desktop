use std::path::Path;
use std::time::Instant;

use chrono::Utc;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::models::{
    BatchOpItemResult, FileListResult, OpsAuditLog, RemoteFileEntry, ServerConfig, TransferProgress,
};
use crate::monitor::AppState;

const PROTECTED_EXACT_PATHS: &[&str] = &[
    "/",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/home",
    "/lib",
    "/lib64",
    "/mnt",
    "/opt",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/srv",
    "/sys",
    "/tmp",
    "/usr",
    "/var",
    "/www",
    "/www/server",
];

pub fn normalize_remote_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return "/".to_string();
    }
    let is_abs = trimmed.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if is_abs {
        if parts.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", parts.join("/"))
        }
    } else if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

pub fn join_remote_path(dir: &str, name: &str) -> String {
    let norm_dir = normalize_remote_path(dir);
    let clean_name = name.trim_start_matches('/');
    if norm_dir == "/" {
        format!("/{}", clean_name)
    } else {
        format!("{}/{}", norm_dir, clean_name)
    }
}

pub fn parent_remote_dir(path: &str) -> String {
    let norm = normalize_remote_path(path);
    if norm == "/" {
        return "/".to_string();
    }
    match norm.rfind('/') {
        Some(0) => "/".to_string(),
        Some(idx) => norm[..idx].to_string(),
        None => ".".to_string(),
    }
}

pub fn basename_remote(path: &str) -> String {
    let norm = normalize_remote_path(path);
    norm.rsplit('/').next().unwrap_or("").to_string()
}

pub fn validate_entry_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("名称不能为空，也不能为 . 或 ..".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("文件或目录名不能包含 /、\\ 或空字符".to_string());
    }
    Ok(())
}

/// 宝塔与系统高危路径护栏：禁止写、删、移动系统关键根目录和宝塔核心面板目录。
pub fn validate_safe_remote_path(path: &str, op: &str) -> Result<String, String> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err("远程路径不能为空或包含空字符".to_string());
    }
    let norm = normalize_remote_path(path);
    if !norm.starts_with('/') {
        return Err(format!("路径必须为绝对路径: {}", path));
    }
    if PROTECTED_EXACT_PATHS.contains(&norm.as_str()) {
        return Err(format!("安全护栏拦截：禁止对系统关键目录 {} 执行{}操作", norm, op));
    }
    if norm == "/www/server/panel" || norm.starts_with("/www/server/panel/") {
        return Err(format!(
            "宝塔安全护栏拦截：禁止对宝塔面板核心目录 {} 执行{}操作",
            norm, op
        ));
    }
    Ok(norm)
}

/// 判断目标目录是否为源路径本身或其子目录（防止递归复制/移动死循环）。
pub fn is_subpath(parent: &str, candidate: &str) -> bool {
    let p = normalize_remote_path(parent);
    let c = normalize_remote_path(candidate);
    if p == "/" {
        return c.starts_with('/');
    }
    c == p || c.starts_with(&format!("{}/", p))
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn format_unix_mode(perm: u32, is_dir: bool, is_symlink: bool) -> (String, String) {
    let type_ch = if is_symlink {
        'l'
    } else if is_dir {
        'd'
    } else {
        '-'
    };
    let bits = perm & 0o777;
    let mut rwx = String::with_capacity(10);
    rwx.push(type_ch);
    for shift in [6, 3, 0] {
        let triad = (bits >> shift) & 0o7;
        rwx.push(if triad & 4 != 0 { 'r' } else { '-' });
        rwx.push(if triad & 2 != 0 { 'w' } else { '-' });
        rwx.push(if triad & 1 != 0 { 'x' } else { '-' });
    }
    (rwx, format!("{:04o}", bits))
}

pub fn generate_copy_name(name: &str, idx: usize) -> String {
    let suffix = if idx <= 1 {
        "_copy".to_string()
    } else {
        format!("_copy{}", idx)
    };
    if let Some(dot_pos) = name.rfind('.') {
        if dot_pos > 0 {
            let (stem, ext) = name.split_at(dot_pos);
            return format!("{}{}{}", stem, suffix, ext);
        }
    }
    format!("{}{}", name, suffix)
}

async fn open_sftp_for_server(
    state: &AppState,
    server_id: i64,
) -> Result<(ServerConfig, SftpSession), String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let auth = state.resolve_server_auth(&srv, None)?;
    let (sftp, new_fp) = state
        .ssh_pool
        .open_sftp_session(&srv, &auth)
        .await?;
    if let Some(fp) = new_fp {
        let _ = state.db.update_server_fingerprint(server_id, &fp);
    }
    Ok((srv, sftp))
}

async fn exec_for_server(
    state: &AppState,
    server_id: i64,
    command: &str,
) -> Result<(ServerConfig, crate::models::CommandExecResult), String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let auth = state.resolve_server_auth(&srv, None)?;
    let (res, new_fp) = state
        .ssh_pool
        .exec_command(&srv, &auth, command, 60)
        .await?;
    if let Some(fp) = new_fp {
        let _ = state.db.update_server_fingerprint(server_id, &fp);
    }
    Ok((srv, res))
}

fn record_file_audit(
    state: &AppState,
    srv: &ServerConfig,
    command: &str,
    exit_code: i32,
    preview: &str,
) {
    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id: srv.id,
        server_name: srv.name.clone(),
        source: "files".to_string(),
        command: command.to_string(),
        exit_code,
        output_preview: preview.chars().take(600).collect(),
        executed_at: Utc::now().timestamp(),
    });
}

async fn resolve_unique_target(
    sftp: &SftpSession,
    target_dir: &str,
    orig_name: &str,
) -> Result<String, String> {
    for idx in 1..=200 {
        let cand_name = generate_copy_name(orig_name, idx);
        let cand_path = join_remote_path(target_dir, &cand_name);
        let exists = sftp
            .try_exists(&cand_path)
            .await
            .map_err(|e| format!("检查目标路径失败: {}", e))?;
        if !exists {
            return Ok(cand_path);
        }
    }
    Err(format!("{} 自动重命名副本次数过多", orig_name))
}

pub async fn list_dir(
    state: &AppState,
    server_id: i64,
    path: Option<String>,
) -> Result<FileListResult, String> {
    let (_srv, sftp) = open_sftp_for_server(state, server_id).await?;
    let raw = path.unwrap_or_default();
    let trimmed = raw.trim();

    let current_path = if trimmed.is_empty() || trimmed == "~" {
        sftp.canonicalize(".")
            .await
            .map_err(|e| format!("获取用户主目录失败: {}", e))?
    } else {
        let norm = normalize_remote_path(trimmed);
        sftp.canonicalize(&norm).await.unwrap_or(norm)
    };

    let read_dir = sftp
        .read_dir(&current_path)
        .await
        .map_err(|e| format!("读取目录 {} 失败: {}", current_path, e))?;

    let mut entries = Vec::new();
    for entry in read_dir {
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let meta = entry.metadata();
        let is_symlink = meta.is_symlink();
        let mut is_dir = meta.is_dir();
        let full_path = join_remote_path(&current_path, &name);

        // 软链接通过 stat 解析目标类型以便前端进入链接目录
        let (size, perm_raw, mtime) = if is_symlink {
            if let Ok(target_meta) = sftp.metadata(&full_path).await {
                is_dir = target_meta.is_dir();
                (
                    target_meta.size.unwrap_or(meta.size.unwrap_or(0)),
                    target_meta.permissions.unwrap_or(meta.permissions.unwrap_or(0)),
                    target_meta.mtime.unwrap_or(meta.mtime.unwrap_or(0)) as i64,
                )
            } else {
                (
                    meta.size.unwrap_or(0),
                    meta.permissions.unwrap_or(0),
                    meta.mtime.unwrap_or(0) as i64,
                )
            }
        } else {
            (
                meta.size.unwrap_or(0),
                meta.permissions.unwrap_or(0),
                meta.mtime.unwrap_or(0) as i64,
            )
        };

        let (permissions, mode_octal) = format_unix_mode(perm_raw, is_dir, is_symlink);
        entries.push(RemoteFileEntry {
            name,
            path: full_path,
            is_dir,
            is_symlink,
            size,
            permissions,
            mode_octal,
            uid: meta.uid,
            gid: meta.gid,
            mtime,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(FileListResult {
        current_path,
        entries,
    })
}

pub async fn create_dir(
    state: &AppState,
    server_id: i64,
    parent_path: &str,
    name: &str,
) -> Result<String, String> {
    validate_entry_name(name)?;
    let target = join_remote_path(parent_path, name.trim());
    let safe_target = validate_safe_remote_path(&target, "新建目录")?;

    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    if sftp
        .try_exists(&safe_target)
        .await
        .map_err(|e| format!("检查目录是否存在失败: {}", e))?
    {
        return Err(format!("目标已存在: {}", safe_target));
    }
    sftp.create_dir(&safe_target)
        .await
        .map_err(|e| format!("创建目录失败: {}", e))?;
    record_file_audit(
        state,
        &srv,
        &format!("sftp mkdir {}", safe_target),
        0,
        "创建目录成功",
    );
    Ok(safe_target)
}

pub async fn create_file(
    state: &AppState,
    server_id: i64,
    parent_path: &str,
    name: &str,
) -> Result<String, String> {
    validate_entry_name(name)?;
    let target = join_remote_path(parent_path, name.trim());
    let safe_target = validate_safe_remote_path(&target, "新建文件")?;

    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    if sftp
        .try_exists(&safe_target)
        .await
        .map_err(|e| format!("检查文件是否存在失败: {}", e))?
    {
        return Err(format!("目标文件已存在: {}", safe_target));
    }
    let mut file = sftp
        .create(&safe_target)
        .await
        .map_err(|e| format!("创建文件失败: {}", e))?;
    file.shutdown()
        .await
        .map_err(|e| format!("关闭新建文件句柄失败: {}", e))?;
    record_file_audit(
        state,
        &srv,
        &format!("sftp touch {}", safe_target),
        0,
        "创建空文件成功",
    );
    Ok(safe_target)
}

pub async fn rename_entry(
    state: &AppState,
    server_id: i64,
    old_path: &str,
    new_name: &str,
) -> Result<String, String> {
    validate_entry_name(new_name)?;
    let safe_old = validate_safe_remote_path(old_path, "重命名")?;
    let parent = parent_remote_dir(&safe_old);
    let new_path = join_remote_path(&parent, new_name.trim());
    let safe_new = validate_safe_remote_path(&new_path, "重命名目标")?;

    if safe_old == safe_new {
        return Ok(safe_new);
    }

    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    if sftp
        .try_exists(&safe_new)
        .await
        .map_err(|e| format!("检查目标名称失败: {}", e))?
    {
        return Err(format!("同名文件或目录已存在: {}", safe_new));
    }
    sftp.rename(&safe_old, &safe_new)
        .await
        .map_err(|e| format!("重命名失败: {}", e))?;
    record_file_audit(
        state,
        &srv,
        &format!("sftp rename {} -> {}", safe_old, safe_new),
        0,
        "重命名成功",
    );
    Ok(safe_new)
}

pub async fn delete_entries(
    state: &AppState,
    server_id: i64,
    paths: Vec<String>,
) -> Result<Vec<BatchOpItemResult>, String> {
    if paths.is_empty() {
        return Err("请选择要删除的文件或目录".to_string());
    }
    let mut safe_paths = Vec::with_capacity(paths.len());
    for p in &paths {
        safe_paths.push(validate_safe_remote_path(p, "删除")?);
    }

    let quoted: Vec<String> = safe_paths.iter().map(|p| shell_quote(p)).collect();
    let cmd = format!("rm -rf -- {}", quoted.join(" "));
    let (srv, res) = exec_for_server(state, server_id, &cmd).await?;
    let ok = res.exit_code == 0;
    let err_msg = if ok {
        "已删除".to_string()
    } else {
        format!("exit={}: {}", res.exit_code, res.stderr.trim())
    };
    record_file_audit(state, &srv, &cmd, res.exit_code, &err_msg);

    if !ok {
        return Err(format!("删除失败: {}", err_msg));
    }

    Ok(safe_paths
        .into_iter()
        .map(|p| BatchOpItemResult {
            source: p,
            target: String::new(),
            ok: true,
            skipped: false,
            message: "已删除".to_string(),
        })
        .collect())
}

pub async fn paste_entries(
    state: &AppState,
    server_id: i64,
    mode: &str,
    sources: Vec<String>,
    target_dir: &str,
    conflict_strategy: &str,
) -> Result<Vec<BatchOpItemResult>, String> {
    if mode != "copy" && mode != "cut" {
        return Err(format!("不支持的粘贴模式: {}", mode));
    }
    if sources.is_empty() {
        return Err("剪贴板为空".to_string());
    }
    let norm_target_dir = normalize_remote_path(target_dir);
    if !norm_target_dir.starts_with('/') {
        return Err("目标目录必须是绝对路径".to_string());
    }
    if norm_target_dir == "/www/server/panel" || norm_target_dir.starts_with("/www/server/panel/") {
        return Err("宝塔安全护栏拦截：禁止粘贴到宝塔面板核心目录".to_string());
    }

    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    let mut results = Vec::with_capacity(sources.len());

    for raw_src in sources {
        let src = if mode == "cut" {
            validate_safe_remote_path(&raw_src, "剪切")?
        } else {
            let n = normalize_remote_path(&raw_src);
            if n == "/" {
                return Err("禁止复制根目录 /".to_string());
            }
            n
        };

        if is_subpath(&src, &norm_target_dir) {
            results.push(BatchOpItemResult {
                source: src,
                target: norm_target_dir.clone(),
                ok: false,
                skipped: false,
                message: "不能将目录复制或移动到自身或其子目录中".to_string(),
            });
            continue;
        }

        let name = basename_remote(&src);
        let initial_dst = join_remote_path(&norm_target_dir, &name);

        if src == initial_dst && mode == "cut" {
            results.push(BatchOpItemResult {
                source: src,
                target: initial_dst,
                ok: true,
                skipped: true,
                message: "源路径与目标路径相同，已跳过".to_string(),
            });
            continue;
        }

        let exists = sftp
            .try_exists(&initial_dst)
            .await
            .map_err(|e| format!("检查目标路径失败: {}", e))?;

        let final_dst = if src == initial_dst && mode == "copy" {
            // 同目录复制总是生成副本名
            resolve_unique_target(&sftp, &norm_target_dir, &name).await?
        } else if exists {
            match conflict_strategy {
                "skip" => {
                    results.push(BatchOpItemResult {
                        source: src,
                        target: initial_dst,
                        ok: true,
                        skipped: true,
                        message: "目标已存在，已跳过".to_string(),
                    });
                    continue;
                }
                "overwrite" => {
                    validate_safe_remote_path(&initial_dst, "覆盖")?
                }
                _ => resolve_unique_target(&sftp, &norm_target_dir, &name).await?,
            }
        } else {
            validate_safe_remote_path(&initial_dst, "粘贴")?
        };

        let cmd = if mode == "copy" {
            format!("cp -a -- {} {}", shell_quote(&src), shell_quote(&final_dst))
        } else {
            format!("mv -f -- {} {}", shell_quote(&src), shell_quote(&final_dst))
        };

        let (_, exec_res) = exec_for_server(state, server_id, &cmd).await?;
        let ok = exec_res.exit_code == 0;
        let msg = if ok {
            if mode == "copy" {
                "复制成功".to_string()
            } else {
                "移动成功".to_string()
            }
        } else {
            format!("exit={}: {}", exec_res.exit_code, exec_res.stderr.trim())
        };
        record_file_audit(state, &srv, &cmd, exec_res.exit_code, &msg);

        results.push(BatchOpItemResult {
            source: src,
            target: final_dst,
            ok,
            skipped: false,
            message: msg,
        });
    }

    Ok(results)
}

fn emit_progress(app: &AppHandle, progress: &TransferProgress) {
    let _ = app.emit("file-transfer-progress", progress);
}

type UploadFileItem = (std::path::PathBuf, String, String);

/// 展开本地文件与目录为 (待创建的远程相对子目录列表, 待上传文件列表)。
pub fn collect_upload_plan(
    local_paths: &[String],
) -> Result<(Vec<String>, Vec<UploadFileItem>), String> {
    let mut dirs_to_create: Vec<String> = Vec::new();
    let mut files_to_upload: Vec<UploadFileItem> = Vec::new();

    for raw in local_paths {
        let lp = std::path::PathBuf::from(raw);
        let meta = std::fs::metadata(&lp)
            .map_err(|e| format!("读取本地路径失败 {}: {}", raw, e))?;
        let base_name = lp
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("无效的文件或目录名称: {}", raw))?
            .to_string();

        if meta.is_file() {
            files_to_upload.push((lp, String::new(), base_name));
            continue;
        }
        if meta.is_dir() {
            // 显式栈遍历目录树，保证父目录排在子目录之前
            let mut stack: Vec<(std::path::PathBuf, String)> = vec![(lp, base_name)];
            while let Some((cur_local, cur_rel)) = stack.pop() {
                dirs_to_create.push(cur_rel.clone());
                let read_dir = std::fs::read_dir(&cur_local)
                    .map_err(|e| format!("读取本地目录失败 {}: {}", cur_local.display(), e))?;
                let mut child_dirs = Vec::new();
                let mut child_files = Vec::new();
                for entry_res in read_dir {
                    let entry = entry_res
                        .map_err(|e| format!("遍历目录项失败 {}: {}", cur_local.display(), e))?;
                    let child_path = entry.path();
                    let child_name = entry.file_name().to_string_lossy().to_string();
                    let ft = entry
                        .file_type()
                        .map_err(|e| format!("读取类型失败 {}: {}", child_path.display(), e))?;
                    if ft.is_dir() {
                        child_dirs.push((child_path, format!("{}/{}", cur_rel, child_name)));
                    } else if ft.is_file() {
                        child_files.push((child_path, cur_rel.clone(), child_name));
                    }
                }
                child_files.sort_by(|a, b| a.2.cmp(&b.2));
                files_to_upload.extend(child_files);
                child_dirs.sort_by(|a, b| b.1.cmp(&a.1)); // 逆序入栈以保持正序出栈
                stack.extend(child_dirs);
            }
        }
    }

    Ok((dirs_to_create, files_to_upload))
}

async fn ensure_remote_dir_all(
    sftp: &SftpSession,
    base_dir: &str,
    rel_dir: &str,
) -> Result<String, String> {
    let mut cur = normalize_remote_path(base_dir);
    for seg in rel_dir.split('/').filter(|s| !s.is_empty()) {
        validate_entry_name(seg)?;
        cur = join_remote_path(&cur, seg);
        let safe_cur = validate_safe_remote_path(&cur, "新建目录")?;
        if !sftp
            .try_exists(&safe_cur)
            .await
            .map_err(|e| format!("检查远程目录失败 {}: {}", safe_cur, e))?
        {
            sftp.create_dir(&safe_cur)
                .await
                .map_err(|e| format!("创建远程目录失败 {}: {}", safe_cur, e))?;
        }
        cur = safe_cur;
    }
    Ok(cur)
}

pub async fn upload_files(
    app: &AppHandle,
    state: &AppState,
    server_id: i64,
    local_paths: Vec<String>,
    remote_dir: &str,
    conflict_strategy: &str,
) -> Result<Vec<BatchOpItemResult>, String> {
    if local_paths.is_empty() {
        return Err("请选择或拖拽要上传的文件或文件夹".to_string());
    }
    let norm_dir = normalize_remote_path(remote_dir);
    if !norm_dir.starts_with('/') {
        return Err("远程目标目录必须是绝对路径".to_string());
    }
    if norm_dir == "/www/server/panel" || norm_dir.starts_with("/www/server/panel/") {
        return Err("宝塔安全护栏拦截：禁止上传文件到宝塔面板核心目录".to_string());
    }

    let (dirs_to_create, files_to_upload) = collect_upload_plan(&local_paths)?;
    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    let mut results = Vec::with_capacity(files_to_upload.len().max(dirs_to_create.len()));

    // 先创建全部需要的远程目录（含空文件夹）
    for rel_dir in &dirs_to_create {
        ensure_remote_dir_all(&sftp, &norm_dir, rel_dir).await?;
    }
    if files_to_upload.is_empty() && !dirs_to_create.is_empty() {
        for rel_dir in &dirs_to_create {
            let dst_dir = join_remote_path(&norm_dir, rel_dir);
            results.push(BatchOpItemResult {
                source: rel_dir.clone(),
                target: dst_dir,
                ok: true,
                skipped: false,
                message: "空目录创建成功".to_string(),
            });
        }
        return Ok(results);
    }

    for (lp, rel_subdir, file_name) in files_to_upload {
        let local_path = lp.to_string_lossy().to_string();
        let display_name = if rel_subdir.is_empty() {
            file_name.clone()
        } else {
            format!("{}/{}", rel_subdir, file_name)
        };
        let dest_dir = if rel_subdir.is_empty() {
            norm_dir.clone()
        } else {
            join_remote_path(&norm_dir, &rel_subdir)
        };
        let task_id = format!("up-{}-{}", Utc::now().timestamp_millis(), results.len());

        let meta = match tokio::fs::metadata(&lp).await {
            Ok(m) => m,
            Err(e) => {
                let err_msg = format!("读取本地文件失败: {}", e);
                emit_progress(
                    app,
                    &TransferProgress {
                        task_id,
                        server_id,
                        direction: "upload".to_string(),
                        file_name: display_name,
                        remote_path: dest_dir.clone(),
                        local_path: local_path.clone(),
                        transferred_bytes: 0,
                        total_bytes: 0,
                        status: "error".to_string(),
                        error: err_msg.clone(),
                    },
                );
                results.push(BatchOpItemResult {
                    source: local_path,
                    target: dest_dir,
                    ok: false,
                    skipped: false,
                    message: err_msg,
                });
                continue;
            }
        };

        let total_bytes = meta.len();
        let initial_remote = join_remote_path(&dest_dir, &file_name);
        let exists = sftp.try_exists(&initial_remote).await.unwrap_or(false);

        let target_remote = if exists {
            match conflict_strategy {
                "skip" => {
                    emit_progress(
                        app,
                        &TransferProgress {
                            task_id,
                            server_id,
                            direction: "upload".to_string(),
                            file_name: display_name,
                            remote_path: initial_remote.clone(),
                            local_path: local_path.clone(),
                            transferred_bytes: 0,
                            total_bytes,
                            status: "skipped".to_string(),
                            error: "目标已存在，已跳过".to_string(),
                        },
                    );
                    results.push(BatchOpItemResult {
                        source: local_path,
                        target: initial_remote,
                        ok: true,
                        skipped: true,
                        message: "目标已存在，已跳过".to_string(),
                    });
                    continue;
                }
                "overwrite" => validate_safe_remote_path(&initial_remote, "覆盖上传")?,
                _ => resolve_unique_target(&sftp, &dest_dir, &file_name).await?,
            }
        } else {
            validate_safe_remote_path(&initial_remote, "上传")?
        };

        let mut local_file = tokio::fs::File::open(&lp)
            .await
            .map_err(|e| format!("打开本地文件失败: {}", e))?;
        let mut remote_file = sftp
            .open_with_flags(
                &target_remote,
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| format!("创建远程文件失败: {}", e))?;

        let mut buf = vec![0u8; 64 * 1024];
        let mut transferred: u64 = 0;
        let mut last_emit = Instant::now();
        let mut err_opt: Option<String> = None;

        emit_progress(
            app,
            &TransferProgress {
                task_id: task_id.clone(),
                server_id,
                direction: "upload".to_string(),
                file_name: display_name.clone(),
                remote_path: target_remote.clone(),
                local_path: local_path.clone(),
                transferred_bytes: 0,
                total_bytes,
                status: "running".to_string(),
                error: String::new(),
            },
        );

        loop {
            match local_file.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = remote_file.write_all(&buf[..n]).await {
                        err_opt = Some(format!("写入远程文件失败: {}", e));
                        break;
                    }
                    transferred += n as u64;
                    if last_emit.elapsed().as_millis() >= 150 {
                        last_emit = Instant::now();
                        emit_progress(
                            app,
                            &TransferProgress {
                                task_id: task_id.clone(),
                                server_id,
                                direction: "upload".to_string(),
                                file_name: display_name.clone(),
                                remote_path: target_remote.clone(),
                                local_path: local_path.clone(),
                                transferred_bytes: transferred,
                                total_bytes,
                                status: "running".to_string(),
                                error: String::new(),
                            },
                        );
                    }
                }
                Err(e) => {
                    err_opt = Some(format!("读取本地文件失败: {}", e));
                    break;
                }
            }
        }

        if err_opt.is_none() {
            if let Err(e) = remote_file.shutdown().await {
                err_opt = Some(format!("刷新关闭远程文件失败: {}", e));
            }
        }

        if let Some(err_msg) = err_opt {
            emit_progress(
                app,
                &TransferProgress {
                    task_id,
                    server_id,
                    direction: "upload".to_string(),
                    file_name: display_name,
                    remote_path: target_remote.clone(),
                    local_path: local_path.clone(),
                    transferred_bytes: transferred,
                    total_bytes,
                    status: "error".to_string(),
                    error: err_msg.clone(),
                },
            );
            record_file_audit(
                state,
                &srv,
                &format!("sftp upload {} -> {}", local_path, target_remote),
                1,
                &err_msg,
            );
            results.push(BatchOpItemResult {
                source: local_path,
                target: target_remote,
                ok: false,
                skipped: false,
                message: err_msg,
            });
        } else {
            emit_progress(
                app,
                &TransferProgress {
                    task_id,
                    server_id,
                    direction: "upload".to_string(),
                    file_name: display_name,
                    remote_path: target_remote.clone(),
                    local_path: local_path.clone(),
                    transferred_bytes: total_bytes,
                    total_bytes,
                    status: "done".to_string(),
                    error: String::new(),
                },
            );
            record_file_audit(
                state,
                &srv,
                &format!("sftp upload {} -> {}", local_path, target_remote),
                0,
                &format!("上传完成 ({} bytes)", total_bytes),
            );
            results.push(BatchOpItemResult {
                source: local_path,
                target: target_remote,
                ok: true,
                skipped: false,
                message: "上传成功".to_string(),
            });
        }
    }

    Ok(results)
}

async fn download_single_with_sftp(
    app: &AppHandle,
    sftp: &SftpSession,
    server_id: i64,
    remote_path: &str,
    local_path: &str,
    idx: usize,
) -> Result<BatchOpItemResult, String> {
    let norm_remote = normalize_remote_path(remote_path);
    let file_name = basename_remote(&norm_remote);
    let task_id = format!("dl-{}-{}", Utc::now().timestamp_millis(), idx);

    let meta = sftp
        .metadata(&norm_remote)
        .await
        .map_err(|e| format!("获取远程文件信息失败 {}: {}", norm_remote, e))?;
    if meta.is_dir() {
        return Ok(BatchOpItemResult {
            source: norm_remote,
            target: local_path.to_string(),
            ok: false,
            skipped: true,
            message: "暂不支持直接下载目录，请进入目录后选择文件".to_string(),
        });
    }

    let total_bytes = meta.size.unwrap_or(0);
    let mut remote_file = sftp
        .open(&norm_remote)
        .await
        .map_err(|e| format!("打开远程文件失败: {}", e))?;
    let mut local_file = tokio::fs::File::create(local_path)
        .await
        .map_err(|e| format!("创建本地文件失败 {}: {}", local_path, e))?;

    let mut buf = vec![0u8; 64 * 1024];
    let mut transferred: u64 = 0;
    let mut last_emit = Instant::now();

    emit_progress(
        app,
        &TransferProgress {
            task_id: task_id.clone(),
            server_id,
            direction: "download".to_string(),
            file_name: file_name.clone(),
            remote_path: norm_remote.clone(),
            local_path: local_path.to_string(),
            transferred_bytes: 0,
            total_bytes,
            status: "running".to_string(),
            error: String::new(),
        },
    );

    loop {
        match remote_file.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = local_file.write_all(&buf[..n]).await {
                    let msg = format!("写入本地文件失败: {}", e);
                    emit_progress(
                        app,
                        &TransferProgress {
                            task_id,
                            server_id,
                            direction: "download".to_string(),
                            file_name,
                            remote_path: norm_remote.clone(),
                            local_path: local_path.to_string(),
                            transferred_bytes: transferred,
                            total_bytes,
                            status: "error".to_string(),
                            error: msg.clone(),
                        },
                    );
                    return Err(msg);
                }
                transferred += n as u64;
                if last_emit.elapsed().as_millis() >= 150 {
                    last_emit = Instant::now();
                    emit_progress(
                        app,
                        &TransferProgress {
                            task_id: task_id.clone(),
                            server_id,
                            direction: "download".to_string(),
                            file_name: file_name.clone(),
                            remote_path: norm_remote.clone(),
                            local_path: local_path.to_string(),
                            transferred_bytes: transferred,
                            total_bytes,
                            status: "running".to_string(),
                            error: String::new(),
                        },
                    );
                }
            }
            Err(e) => {
                let msg = format!("读取远程文件失败: {}", e);
                emit_progress(
                    app,
                    &TransferProgress {
                        task_id,
                        server_id,
                        direction: "download".to_string(),
                        file_name,
                        remote_path: norm_remote.clone(),
                        local_path: local_path.to_string(),
                        transferred_bytes: transferred,
                        total_bytes,
                        status: "error".to_string(),
                        error: msg.clone(),
                    },
                );
                return Err(msg);
            }
        }
    }

    local_file
        .flush()
        .await
        .map_err(|e| format!("刷新本地文件失败: {}", e))?;

    emit_progress(
        app,
        &TransferProgress {
            task_id,
            server_id,
            direction: "download".to_string(),
            file_name,
            remote_path: norm_remote.clone(),
            local_path: local_path.to_string(),
            transferred_bytes: transferred.max(total_bytes),
            total_bytes,
            status: "done".to_string(),
            error: String::new(),
        },
    );

    Ok(BatchOpItemResult {
        source: norm_remote,
        target: local_path.to_string(),
        ok: true,
        skipped: false,
        message: "下载成功".to_string(),
    })
}

pub async fn download_file(
    app: &AppHandle,
    state: &AppState,
    server_id: i64,
    remote_path: &str,
    local_path: &str,
) -> Result<BatchOpItemResult, String> {
    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    let res = download_single_with_sftp(app, &sftp, server_id, remote_path, local_path, 0).await?;
    record_file_audit(
        state,
        &srv,
        &format!("sftp download {} -> {}", res.source, res.target),
        if res.ok { 0 } else { 1 },
        &res.message,
    );
    Ok(res)
}

pub async fn download_to_dir(
    app: &AppHandle,
    state: &AppState,
    server_id: i64,
    remote_paths: Vec<String>,
    local_dir: &str,
) -> Result<Vec<BatchOpItemResult>, String> {
    if remote_paths.is_empty() {
        return Err("请选择要下载的远程文件".to_string());
    }
    let dir_path = Path::new(local_dir);
    if !dir_path.exists() {
        tokio::fs::create_dir_all(dir_path)
            .await
            .map_err(|e| format!("创建本地保存目录失败: {}", e))?;
    }
    let (srv, sftp) = open_sftp_for_server(state, server_id).await?;
    let mut results = Vec::with_capacity(remote_paths.len());

    for (idx, rp) in remote_paths.into_iter().enumerate() {
        let name = basename_remote(&rp);
        let dst_path = dir_path.join(&name);
        let dst_str = dst_path.to_string_lossy().to_string();
        match download_single_with_sftp(app, &sftp, server_id, &rp, &dst_str, idx).await {
            Ok(item) => {
                record_file_audit(
                    state,
                    &srv,
                    &format!("sftp download {} -> {}", item.source, item.target),
                    if item.ok { 0 } else { 1 },
                    &item.message,
                );
                results.push(item);
            }
            Err(e) => {
                results.push(BatchOpItemResult {
                    source: rp,
                    target: dst_str,
                    ok: false,
                    skipped: false,
                    message: e,
                });
            }
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_join_paths() {
        assert_eq!(normalize_remote_path("/www//wwwroot/./site/../app/"), "/www/wwwroot/app");
        assert_eq!(normalize_remote_path("/"), "/");
        assert_eq!(join_remote_path("/", "etc"), "/etc");
        assert_eq!(join_remote_path("/www/wwwroot", "index.html"), "/www/wwwroot/index.html");
        assert_eq!(parent_remote_dir("/www/wwwroot/index.html"), "/www/wwwroot");
        assert_eq!(parent_remote_dir("/etc"), "/");
    }

    #[test]
    fn test_safe_remote_path_and_baota_guard() {
        assert!(validate_safe_remote_path("/", "删除").is_err());
        assert!(validate_safe_remote_path("/etc", "删除").is_err());
        assert!(validate_safe_remote_path("/www/server", "删除").is_err());
        assert!(validate_safe_remote_path("/www/server/panel", "删除").is_err());
        assert!(validate_safe_remote_path("/www/server/panel/BTPanel/__init__.py", "覆盖").is_err());
        assert!(validate_safe_remote_path("/www/wwwroot/mysite/index.html", "删除").is_ok());
        assert!(validate_safe_remote_path("/root/test.log", "删除").is_ok());
    }

    #[test]
    fn test_is_subpath_prevents_recursion() {
        assert!(is_subpath("/www/wwwroot/site", "/www/wwwroot/site"));
        assert!(is_subpath("/www/wwwroot/site", "/www/wwwroot/site/sub/a"));
        assert!(!is_subpath("/www/wwwroot/site", "/www/wwwroot/site2"));
    }

    #[test]
    fn test_shell_quote_escapes_special_chars() {
        assert_eq!(shell_quote("/tmp/a b'c$(rm)"), "'/tmp/a b'\\''c$(rm)'");
    }

    #[test]
    fn test_format_unix_mode_and_copy_name() {
        assert_eq!(format_unix_mode(0o40755, true, false), ("drwxr-xr-x".to_string(), "0755".to_string()));
        assert_eq!(format_unix_mode(0o100644, false, false), ("-rw-r--r--".to_string(), "0644".to_string()));
        assert_eq!(generate_copy_name("nginx.conf", 1), "nginx_copy.conf");
        assert_eq!(generate_copy_name("nginx.conf", 2), "nginx_copy2.conf");
        assert_eq!(generate_copy_name("logs", 1), "logs_copy");
        assert_eq!(generate_copy_name(".env", 1), ".env_copy");
    }

    #[test]
    fn test_collect_upload_plan_files_and_dirs() {
        let root = std::env::temp_dir().join(format!("serverops_upload_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sub_a = root.join("bundle").join("assets");
        let empty_sub = root.join("bundle").join("empty_dir");
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&empty_sub).unwrap();

        let top_file = root.join("readme.txt");
        let nested_file = sub_a.join("app.js");
        std::fs::write(&top_file, b"hello").unwrap();
        std::fs::write(&nested_file, b"console.log(1)").unwrap();

        let inputs = vec![
            top_file.to_string_lossy().to_string(),
            root.join("bundle").to_string_lossy().to_string(),
        ];
        let (dirs, files) = collect_upload_plan(&inputs).unwrap();

        assert!(dirs.contains(&"bundle".to_string()));
        assert!(dirs.contains(&"bundle/assets".to_string()));
        assert!(dirs.contains(&"bundle/empty_dir".to_string()));
        assert_eq!(dirs[0], "bundle"); // 父目录必须在子目录之前创建

        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|(_, rel, name)| rel.is_empty() && name == "readme.txt"));
        assert!(files.iter().any(|(_, rel, name)| rel == "bundle/assets" && name == "app.js"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

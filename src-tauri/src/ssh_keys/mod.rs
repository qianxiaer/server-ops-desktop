//! SSH 密钥管理核心模块：
//! 1. 本地密钥库信封加密（AES-256-GCM + Windows 凭据管理器 32 字节主密钥，避开单条凭据 2560 字节上限）。
//! 2. 纯 Rust 密钥生成（Ed25519 / RSA 2048 / RSA 4096 / ECDSA P-256 / P-384）、多格式导入、~/.ssh 扫描、改密与导出。
//! 3. 远端 authorized_keys 精确解析（兼容 OpenSSH options）、权限检测与修复、幂等 Base64 原子写入与防自锁撤销。
//! 4. 批量分发公钥到多台服务器，支持「实测握手成功后再自动切换认证方式」。
//! 5. 远端 sshd 安全巡检与受控加固（防自锁前置校验 + 01-serverops-ssh.conf 优先命中 + sshd -t 失败自动回滚）。

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::Utc;
use rand_core::{OsRng, RngCore};
use russh::keys::ssh_key::private::{KeypairData, RsaKeypair};
use russh::keys::ssh_key::public::{EcdsaPublicKey, KeyData};
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, HashAlg, LineEnding, PrivateKey, PublicKey};
use russh::keys::decode_secret_key;

use crate::db::Database;
use crate::models::{
    ImportLegacyServerKeysResult, ImportRemoteKeyInput, LocalSshKeyCandidate, OpsAuditLog,
    RemoteAuthorizedKeyItem, RemoteAuthorizedKeysResult, RemoteKeyGenerateInput,
    RemoteKeyPairItem, RemoteKeyPairsResult, RemoteUserInfo, ServerConfig,
    SshKeyChangePassphraseInput, SshKeyDeployInput, SshKeyDeployServerResult,
    SshKeyGenerateInput, SshKeyImportInput, SshKeyItem, SshKeyRecord, SshKeyUpdateInput,
    SshdPolicyUpdateInput, SshdPolicyUpdateResult, SshdSecurityItem, SshdSecurityStatus,
};
use crate::monitor::AppState;
use crate::run_ssh_ops_with_timeout;
use crate::secret::SecretStore;
use crate::ssh::SshPool;
use crate::terminal::shell_quote_posix;

const VAULT_ENC_PREFIX: &str = "v1:";
const SCAN_HEAD_BYTES: usize = 16 * 1024;
const SSH_TIMEOUT_FAST: u64 = 25;

// ───────────────────────── 1. AES-256-GCM 信封加解密 ─────────────────────────

pub fn encrypt_vault_pem(secrets: &SecretStore, pem: &str) -> Result<String, String> {
    if pem.trim().is_empty() {
        return Err("私钥内容不能为空".to_string());
    }
    let master = secrets.get_or_create_vault_master_key()?;
    let cipher = Aes256Gcm::new_from_slice(&master)
        .map_err(|e| format!("初始化 AES-256-GCM 失败: {}", e))?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(nonce, pem.as_bytes())
        .map_err(|e| format!("加密私钥失败: {}", e))?;
    Ok(format!(
        "{}{}:{}",
        VAULT_ENC_PREFIX,
        B64.encode(nonce_bytes),
        B64.encode(ct)
    ))
}

pub fn decrypt_vault_pem(secrets: &SecretStore, enc: &str) -> Result<String, String> {
    let body = enc
        .strip_prefix(VAULT_ENC_PREFIX)
        .ok_or_else(|| "AUTH_FAILED: 托管私钥密文格式不受支持".to_string())?;
    let (nonce_b64, ct_b64) = body
        .split_once(':')
        .ok_or_else(|| "AUTH_FAILED: 托管私钥密文结构损坏".to_string())?;
    let nonce_bytes = B64
        .decode(nonce_b64.trim())
        .map_err(|e| format!("AUTH_FAILED: 解码私钥 Nonce 失败: {}", e))?;
    if nonce_bytes.len() != 12 {
        return Err("AUTH_FAILED: 私钥 Nonce 长度非法".to_string());
    }
    let ct = B64
        .decode(ct_b64.trim())
        .map_err(|e| format!("AUTH_FAILED: 解码私钥密文失败: {}", e))?;
    let master = secrets.get_or_create_vault_master_key()?;
    let cipher = Aes256Gcm::new_from_slice(&master)
        .map_err(|e| format!("AUTH_FAILED: 初始化 AES-256-GCM 失败: {}", e))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ct.as_ref())
        .map_err(|_| {
            "AUTH_FAILED: 解密托管私钥失败（可能系统凭据中的主密钥已变动或数据已损坏）".to_string()
        })?;
    String::from_utf8(plain).map_err(|_| "AUTH_FAILED: 解密后的私钥编码非 UTF-8".to_string())
}

// ───────────────────────── 2. 密钥元信息、生成与解析 ─────────────────────────

pub fn extract_public_key_meta(pub_key: &PublicKey) -> (String, u32, String, String) {
    let (alg, bits) = match pub_key.key_data() {
        KeyData::Ed25519(_) => ("ed25519".to_string(), 256u32),
        KeyData::Rsa(rsa_pub) => {
            let b = rsa_pub.n.as_positive_bytes().unwrap_or(&[]);
            let bit_len = if b.is_empty() {
                0
            } else {
                (b.len() * 8 - b[0].leading_zeros() as usize) as u32
            };
            ("rsa".to_string(), bit_len)
        }
        KeyData::Ecdsa(ec) => match ec {
            EcdsaPublicKey::NistP256(_) => ("ecdsa-p256".to_string(), 256u32),
            EcdsaPublicKey::NistP384(_) => ("ecdsa-p384".to_string(), 384u32),
            EcdsaPublicKey::NistP521(_) => ("ecdsa-p521".to_string(), 521u32),
        },
        KeyData::SkEd25519(_) => ("sk-ed25519".to_string(), 256u32),
        KeyData::SkEcdsaSha2NistP256(_) => ("sk-ecdsa-p256".to_string(), 256u32),
        _ => (pub_key.algorithm().as_str().to_string(), 0u32),
    };
    let fp = pub_key.fingerprint(HashAlg::Sha256).to_string();
    let openssh = pub_key.to_openssh().unwrap_or_default();
    (alg, bits, fp, openssh)
}

fn validate_local_key_filename(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return Err("本地私钥文件名不能为空且长度不能超过 80 字符".to_string());
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.starts_with('.')
    {
        return Err(format!("文件名非法: {}", trimmed));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("文件名仅支持字母、数字、下划线(_)、中划线(-)与点(.)".to_string());
    }
    Ok(trimmed.to_string())
}

fn is_likely_encrypted_pem(pem: &str) -> bool {
    let upper = pem.to_ascii_uppercase();
    upper.contains("BEGIN ENCRYPTED PRIVATE KEY")
        || upper.contains("PROC-TYPE: 4,ENCRYPTED")
        || upper.contains("ENCRYPTION: ")
}

struct ParsedKeyMeta {
    algorithm: String,
    key_bits: u32,
    fingerprint: String,
    public_key: String,
    comment: String,
    is_encrypted: bool,
    passphrase_verified: bool,
}

fn parse_private_key_material(pem: &str, passphrase: Option<&str>) -> Result<ParsedKeyMeta, String> {
    let trimmed = pem.trim();
    if trimmed.is_empty() {
        return Err("私钥内容不能为空".to_string());
    }
    let pass = passphrase.map(str::trim).filter(|s| !s.is_empty());

    // 先尝试通过 OpenSSH 原生解析（可在无口令时识别 encrypted 并读取公钥元数据）
    let openssh_probe = PrivateKey::from_openssh(trimmed).ok();
    let detected_encrypted = openssh_probe
        .as_ref()
        .map(|k| k.is_encrypted())
        .unwrap_or_else(|| is_likely_encrypted_pem(trimmed));

    match decode_secret_key(trimmed, pass) {
        Ok(key) => {
            let (alg, bits, fp, pub_line) = extract_public_key_meta(key.public_key());
            let comment = key.comment().to_string();
            Ok(ParsedKeyMeta {
                algorithm: alg,
                key_bits: bits,
                fingerprint: fp,
                public_key: pub_line,
                comment,
                is_encrypted: detected_encrypted,
                passphrase_verified: detected_encrypted && pass.is_some(),
            })
        }
        Err(err) => {
            if detected_encrypted && pass.is_none() {
                if let Some(k) = openssh_probe {
                    let (alg, bits, fp, pub_line) = extract_public_key_meta(k.public_key());
                    let comment = k.comment().to_string();
                    return Ok(ParsedKeyMeta {
                        algorithm: alg,
                        key_bits: bits,
                        fingerprint: fp,
                        public_key: pub_line,
                        comment,
                        is_encrypted: true,
                        passphrase_verified: false,
                    });
                }
                return Err(
                    "检测到该私钥已加密（PKCS#8/传统 PEM/PPK），请输入私钥口令后重试".to_string(),
                );
            }
            if detected_encrypted && pass.is_some() {
                return Err(format!("私钥口令错误或无法解密该私钥: {}", err));
            }
            Err(format!("私钥格式解析失败: {}", err))
        }
    }
}

struct GeneratedKeyBundle {
    private_pem: String,
    public_key: String,
    algorithm: String,
    key_bits: u32,
    fingerprint: String,
    comment: String,
    has_passphrase: bool,
    saved_file_path: String,
}

fn generate_keypair_sync(input: &SshKeyGenerateInput) -> Result<GeneratedKeyBundle, String> {
    let comment = if input.comment.trim().is_empty() {
        format!("{}@serverops", input.name.trim())
    } else {
        input.comment.trim().to_string()
    };
    if comment.contains('\n') || comment.contains('\r') {
        return Err("密钥注释不能包含换行符".to_string());
    }

    let raw_key = match input.algorithm.trim().to_ascii_lowercase().as_str() {
        "ed25519" | "" => {
            let mut k = PrivateKey::random(&mut OsRng, Algorithm::Ed25519)
                .map_err(|e| format!("生成 Ed25519 密钥失败: {}", e))?;
            k.set_comment(comment.clone());
            k
        }
        "rsa-2048" | "rsa2048" => {
            let kp = RsaKeypair::random(&mut OsRng, 2048)
                .map_err(|e| format!("生成 RSA-2048 密钥失败: {}", e))?;
            PrivateKey::new(KeypairData::from(kp), comment.clone())
                .map_err(|e| format!("封装 RSA-2048 私钥失败: {}", e))?
        }
        "rsa-4096" | "rsa4096" | "rsa" => {
            let kp = RsaKeypair::random(&mut OsRng, 4096)
                .map_err(|e| format!("生成 RSA-4096 密钥失败: {}", e))?;
            PrivateKey::new(KeypairData::from(kp), comment.clone())
                .map_err(|e| format!("封装 RSA-4096 私钥失败: {}", e))?
        }
        "ecdsa-p256" | "ecdsa256" => {
            let mut k = PrivateKey::random(
                &mut OsRng,
                Algorithm::Ecdsa {
                    curve: EcdsaCurve::NistP256,
                },
            )
            .map_err(|e| format!("生成 ECDSA P-256 密钥失败: {}", e))?;
            k.set_comment(comment.clone());
            k
        }
        "ecdsa-p384" | "ecdsa384" => {
            let mut k = PrivateKey::random(
                &mut OsRng,
                Algorithm::Ecdsa {
                    curve: EcdsaCurve::NistP384,
                },
            )
            .map_err(|e| format!("生成 ECDSA P-384 密钥失败: {}", e))?;
            k.set_comment(comment.clone());
            k
        }
        other => {
            return Err(format!(
                "不支持的密钥算法: {}（支持 ed25519 / rsa-2048 / rsa-4096 / ecdsa-p256 / ecdsa-p384）",
                other
            ));
        }
    };

    let (alg, bits, fp, pub_line) = extract_public_key_meta(raw_key.public_key());
    let pass_opt = input.passphrase.as_deref().filter(|s| !s.is_empty());
    let final_key = if let Some(pass) = pass_opt {
        raw_key
            .encrypt(&mut OsRng, pass)
            .map_err(|e| format!("使用口令加密私钥失败: {}", e))?
    } else {
        raw_key
    };
    let pem = final_key
        .to_openssh(LineEnding::LF)
        .map_err(|e| format!("编码 OpenSSH 私钥失败: {}", e))?
        .to_string();

    let mut saved_file_path = String::new();
    if input.save_to_local_ssh {
        let home = dirs::home_dir().ok_or_else(|| "无法定位本机用户主目录".to_string())?;
        let ssh_dir = home.join(".ssh");
        std::fs::create_dir_all(&ssh_dir)
            .map_err(|e| format!("创建 {} 失败: {}", ssh_dir.display(), e))?;
        let fname = if input.local_filename.trim().is_empty() {
            let slug: String = input
                .name
                .trim()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let base = if slug.trim_matches('_').is_empty() {
                format!("id_{}", alg.replace('-', "_"))
            } else {
                format!("id_{}", slug.trim_matches('_'))
            };
            base
        } else {
            validate_local_key_filename(&input.local_filename)?
        };
        let priv_path = ssh_dir.join(&fname);
        let pub_path = ssh_dir.join(format!("{}.pub", fname));
        if priv_path.exists() || pub_path.exists() {
            return Err(format!(
                "目标文件已存在，已取消写入以防覆盖: {}",
                priv_path.display()
            ));
        }
        std::fs::write(&priv_path, pem.as_bytes())
            .map_err(|e| format!("写入本地私钥失败 {}: {}", priv_path.display(), e))?;
        std::fs::write(&pub_path, format!("{}\n", pub_line.trim()).as_bytes())
            .map_err(|e| format!("写入本地公钥失败 {}: {}", pub_path.display(), e))?;
        saved_file_path = priv_path.to_string_lossy().to_string();
    }

    Ok(GeneratedKeyBundle {
        private_pem: pem,
        public_key: pub_line,
        algorithm: alg,
        key_bits: bits,
        fingerprint: fp,
        comment,
        has_passphrase: pass_opt.is_some(),
        saved_file_path,
    })
}

fn to_item(state: &AppState, rec: SshKeyRecord, server_map: &HashMap<i64, Vec<(i64, String)>>) -> SshKeyItem {
    let bound = server_map.get(&rec.id).cloned().unwrap_or_default();
    let has_saved_passphrase = state
        .secrets
        .has_secret(&SecretStore::ssh_key_passphrase(rec.id));
    SshKeyItem {
        id: rec.id,
        name: rec.name,
        group_name: rec.group_name,
        remark: rec.remark,
        storage_mode: rec.storage_mode,
        algorithm: rec.algorithm,
        key_bits: rec.key_bits,
        fingerprint: rec.fingerprint,
        public_key: rec.public_key,
        comment: rec.comment,
        file_path: rec.file_path,
        has_passphrase: rec.has_passphrase,
        has_saved_passphrase,
        bound_server_ids: bound.iter().map(|(id, _)| *id).collect(),
        bound_server_names: bound.into_iter().map(|(_, n)| n).collect(),
        created_at: rec.created_at,
        updated_at: rec.updated_at,
    }
}

fn build_bound_server_map(db: &Database) -> HashMap<i64, Vec<(i64, String)>> {
    let mut map: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    if let Ok(servers) = db.list_servers() {
        for s in servers {
            if let Some(kid) = s.ssh_key_id {
                map.entry(kid).or_default().push((s.id, s.name));
            }
        }
    }
    map
}

pub fn list_keys(state: &AppState) -> Result<Vec<SshKeyItem>, String> {
    let recs = state.db.list_ssh_keys()?;
    let bound_map = build_bound_server_map(&state.db);
    Ok(recs
        .into_iter()
        .map(|r| to_item(state, r, &bound_map))
        .collect())
}

pub async fn generate_key(
    state: &AppState,
    input: SshKeyGenerateInput,
) -> Result<SshKeyItem, String> {
    if input.name.trim().is_empty() {
        return Err("密钥名称不能为空".to_string());
    }
    let input_clone = input.clone();
    let bundle = tokio::task::spawn_blocking(move || generate_keypair_sync(&input_clone))
        .await
        .map_err(|e| format!("生成密钥线程异常: {}", e))??;

    let enc = encrypt_vault_pem(&state.secrets, &bundle.private_pem)?;
    let id = state.db.insert_ssh_key(&SshKeyRecord {
        id: 0,
        name: input.name.trim().to_string(),
        group_name: input.group_name.trim().to_string(),
        remark: input.remark.trim().to_string(),
        storage_mode: "vault".to_string(),
        algorithm: bundle.algorithm,
        key_bits: bundle.key_bits,
        fingerprint: bundle.fingerprint,
        public_key: bundle.public_key,
        comment: bundle.comment,
        file_path: bundle.saved_file_path,
        private_key_enc: enc,
        has_passphrase: bundle.has_passphrase,
        created_at: 0,
        updated_at: 0,
    })?;

    if bundle.has_passphrase {
        if let Some(ref pass) = input.passphrase {
            if !pass.is_empty() && input.remember_passphrase {
                state.secrets.save_secret(
                    &SecretStore::ssh_key_passphrase(id),
                    pass,
                    true,
                )?;
            }
        }
    }

    let rec = state
        .db
        .get_ssh_key(id)?
        .ok_or_else(|| "生成后读取密钥失败".to_string())?;
    Ok(to_item(state, rec, &build_bound_server_map(&state.db)))
}

pub fn import_key(state: &AppState, input: SshKeyImportInput) -> Result<SshKeyItem, String> {
    if input.name.trim().is_empty() {
        return Err("密钥名称不能为空".to_string());
    }
    let mode = if input.storage_mode == "file" {
        "file"
    } else {
        "vault"
    };

    let pem_text = if !input.private_key_pem.trim().is_empty() {
        if mode == "file" {
            return Err("仅引用本机文件模式请直接选择本地私钥文件路径".to_string());
        }
        input.private_key_pem.clone()
    } else if !input.file_path.trim().is_empty() {
        std::fs::read_to_string(input.file_path.trim())
            .map_err(|e| format!("读取私钥文件失败 {}: {}", input.file_path.trim(), e))?
    } else {
        return Err("请选择私钥文件或粘贴私钥 PEM 内容".to_string());
    };

    let meta = parse_private_key_material(&pem_text, input.passphrase.as_deref())?;
    let private_key_enc = if mode == "vault" {
        encrypt_vault_pem(&state.secrets, &pem_text)?
    } else {
        String::new()
    };

    let id = state.db.insert_ssh_key(&SshKeyRecord {
        id: 0,
        name: input.name.trim().to_string(),
        group_name: input.group_name.trim().to_string(),
        remark: input.remark.trim().to_string(),
        storage_mode: mode.to_string(),
        algorithm: meta.algorithm,
        key_bits: meta.key_bits,
        fingerprint: meta.fingerprint,
        public_key: meta.public_key,
        comment: meta.comment,
        file_path: input.file_path.trim().to_string(),
        private_key_enc,
        has_passphrase: meta.is_encrypted,
        created_at: 0,
        updated_at: 0,
    })?;

    if meta.is_encrypted && meta.passphrase_verified {
        if let Some(ref pass) = input.passphrase {
            if !pass.is_empty() && input.remember_passphrase {
                state
                    .secrets
                    .save_secret(&SecretStore::ssh_key_passphrase(id), pass, true)?;
            }
        }
    }

    let rec = state
        .db
        .get_ssh_key(id)?
        .ok_or_else(|| "导入后读取密钥失败".to_string())?;
    Ok(to_item(state, rec, &build_bound_server_map(&state.db)))
}

pub fn scan_local_ssh_dir(db: &Database) -> Result<Vec<LocalSshKeyCandidate>, String> {
    let Some(home) = dirs::home_dir() else {
        return Ok(Vec::new());
    };
    let ssh_dir = home.join(".ssh");
    if !ssh_dir.exists() {
        return Ok(Vec::new());
    }
    let existing = db.list_ssh_keys().unwrap_or_default();
    let entries = std::fs::read_dir(&ssh_dir)
        .map_err(|e| format!("读取 {} 失败: {}", ssh_dir.display(), e))?;

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        let lower = fname.to_ascii_lowercase();
        if lower == "config"
            || lower.starts_with("known_hosts")
            || lower.starts_with("authorized_keys")
            || lower.ends_with(".pub")
            || lower.ends_with(".log")
            || lower.contains(".bak")
        {
            continue;
        }

        let mut head = Vec::with_capacity(SCAN_HEAD_BYTES.min(8192));
        if let Ok(file) = std::fs::File::open(&path) {
            let _ = file.take(SCAN_HEAD_BYTES as u64).read_to_end(&mut head);
        } else {
            continue;
        }
        let text = String::from_utf8_lossy(&head);
        if !text.contains("PRIVATE KEY-----") && !text.starts_with("PuTTY-User-Key-File-") {
            continue;
        }

        let file_path = path.to_string_lossy().to_string();
        let pub_candidate = PathBuf::from(format!("{}.pub", file_path));
        let pub_path = if pub_candidate.exists() {
            pub_candidate.to_string_lossy().to_string()
        } else {
            String::new()
        };

        let mut cand = LocalSshKeyCandidate {
            filename: fname,
            file_path: file_path.clone(),
            pub_path: pub_path.clone(),
            algorithm: String::new(),
            key_bits: 0,
            fingerprint: String::new(),
            comment: String::new(),
            is_encrypted: is_likely_encrypted_pem(&text),
            already_imported: false,
            existing_key_name: String::new(),
            parse_error: String::new(),
        };

        if let Ok(full_text) = std::fs::read_to_string(&path) {
            match parse_private_key_material(&full_text, None) {
                Ok(meta) => {
                    cand.algorithm = meta.algorithm;
                    cand.key_bits = meta.key_bits;
                    cand.fingerprint = meta.fingerprint;
                    cand.comment = meta.comment;
                    cand.is_encrypted = meta.is_encrypted;
                }
                Err(e) => {
                    // 传统加密私钥若旁有 .pub 文件则读公钥补全指纹
                    if !pub_path.is_empty() {
                        if let Ok(pub_txt) = std::fs::read_to_string(&pub_path) {
                            if let Ok(pk) = PublicKey::from_openssh(pub_txt.trim()) {
                                let (alg, bits, fp, _) = extract_public_key_meta(&pk);
                                cand.algorithm = alg;
                                cand.key_bits = bits;
                                cand.fingerprint = fp;
                                cand.comment = pk.comment().to_string();
                            } else {
                                cand.parse_error = e;
                            }
                        } else {
                            cand.parse_error = e;
                        }
                    } else {
                        cand.parse_error = e;
                    }
                }
            }
        }

        if !cand.fingerprint.is_empty() {
            if let Some(matched) = existing.iter().find(|k| k.fingerprint == cand.fingerprint) {
                cand.already_imported = true;
                cand.existing_key_name = matched.name.clone();
            }
        } else if let Some(matched) = existing.iter().find(|k| k.file_path == cand.file_path) {
            cand.already_imported = true;
            cand.existing_key_name = matched.name.clone();
        }

        out.push(cand);
    }

    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    Ok(out)
}

pub async fn update_key(state: &AppState, input: SshKeyUpdateInput) -> Result<SshKeyItem, String> {
    if input.name.trim().is_empty() {
        return Err("密钥名称不能为空".to_string());
    }
    let rec = state
        .db
        .get_ssh_key(input.id)?
        .ok_or_else(|| "SSH 密钥不存在".to_string())?;

    let new_file_path = if rec.storage_mode == "file" {
        if let Some(ref fp) = input.file_path {
            if fp.trim().is_empty() {
                return Err("本机引用模式私钥路径不能为空".to_string());
            }
            Some(fp.trim())
        } else {
            None
        }
    } else {
        None
    };

    state.db.update_ssh_key_meta(
        input.id,
        &input.name,
        &input.group_name,
        &input.remark,
        new_file_path,
    )?;

    if input.clear_saved_passphrase {
        state
            .secrets
            .delete_secret(&SecretStore::ssh_key_passphrase(input.id));
    } else if let Some(ref pass) = input.passphrase {
        if !pass.is_empty() {
            // 先校验口令是否正确
            verify_key_passphrase(state, input.id, Some(pass.as_str()))?;
            state.secrets.save_secret(
                &SecretStore::ssh_key_passphrase(input.id),
                pass,
                input.remember_passphrase,
            )?;
        }
    }

    // 失效绑定服务器的连接池，下次使用新设置
    for (srv_id, _) in state.db.list_servers_by_ssh_key(input.id)? {
        state.ssh_pool.invalidate(srv_id).await;
    }

    let updated = state
        .db
        .get_ssh_key(input.id)?
        .ok_or_else(|| "读取更新后密钥失败".to_string())?;
    Ok(to_item(state, updated, &build_bound_server_map(&state.db)))
}

pub fn verify_key_passphrase(
    state: &AppState,
    key_id: i64,
    passphrase: Option<&str>,
) -> Result<bool, String> {
    let rec = state
        .db
        .get_ssh_key(key_id)?
        .ok_or_else(|| "SSH 密钥不存在".to_string())?;
    let pem = if rec.storage_mode == "vault" {
        decrypt_vault_pem(&state.secrets, &rec.private_key_enc)?
    } else {
        std::fs::read_to_string(rec.file_path.trim())
            .map_err(|e| format!("读取私钥文件失败: {}", e))?
    };
    let effective = passphrase
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| state.secrets.get_secret(&SecretStore::ssh_key_passphrase(key_id)));
    decode_secret_key(&pem, effective.as_deref().filter(|s| !s.is_empty()))
        .map_err(|e| format!("口令验证失败: {}", e))?;
    Ok(true)
}

pub async fn change_vault_passphrase(
    state: &AppState,
    input: SshKeyChangePassphraseInput,
) -> Result<SshKeyItem, String> {
    let rec = state
        .db
        .get_ssh_key(input.id)?
        .ok_or_else(|| "SSH 密钥不存在".to_string())?;
    if rec.storage_mode != "vault" {
        return Err("仅「托管加密」模式的密钥支持直接修改私钥口令；本机引用文件请在外部修改后更新保存的口令".to_string());
    }
    let pem = decrypt_vault_pem(&state.secrets, &rec.private_key_enc)?;
    let old_pass = input
        .old_passphrase
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| state.secrets.get_secret(&SecretStore::ssh_key_passphrase(input.id)));
    let decrypted = decode_secret_key(&pem, old_pass.as_deref().filter(|s| !s.is_empty()))
        .map_err(|e| format!("原口令验证失败，无法修改: {}", e))?;

    let new_pass = input.new_passphrase.as_deref().filter(|s| !s.is_empty());
    let new_key = if let Some(np) = new_pass {
        decrypted
            .encrypt(&mut OsRng, np)
            .map_err(|e| format!("重新加密私钥失败: {}", e))?
    } else {
        decrypted
    };
    let new_pem = new_key
        .to_openssh(LineEnding::LF)
        .map_err(|e| format!("重新编码 OpenSSH 私钥失败: {}", e))?
        .to_string();
    let new_enc = encrypt_vault_pem(&state.secrets, &new_pem)?;
    let has_pass = new_pass.is_some();
    state
        .db
        .update_ssh_key_vault_secret(input.id, &new_enc, has_pass)?;

    if let Some(np) = new_pass {
        if input.remember_passphrase {
            state
                .secrets
                .save_secret(&SecretStore::ssh_key_passphrase(input.id), np, true)?;
        } else {
            state
                .secrets
                .delete_secret(&SecretStore::ssh_key_passphrase(input.id));
        }
    } else {
        state
            .secrets
            .delete_secret(&SecretStore::ssh_key_passphrase(input.id));
    }

    for (srv_id, _) in state.db.list_servers_by_ssh_key(input.id)? {
        state.ssh_pool.invalidate(srv_id).await;
    }

    let updated = state
        .db
        .get_ssh_key(input.id)?
        .ok_or_else(|| "读取更新后密钥失败".to_string())?;
    Ok(to_item(state, updated, &build_bound_server_map(&state.db)))
}

pub fn export_private_key_to_path(
    state: &AppState,
    key_id: i64,
    dest_path: &str,
    include_public_file: bool,
) -> Result<String, String> {
    let target = dest_path.trim();
    if target.is_empty() {
        return Err("导出目标路径不能为空".to_string());
    }
    let rec = state
        .db
        .get_ssh_key(key_id)?
        .ok_or_else(|| "SSH 密钥不存在".to_string())?;
    let pem = if rec.storage_mode == "vault" {
        decrypt_vault_pem(&state.secrets, &rec.private_key_enc)?
    } else {
        std::fs::read_to_string(rec.file_path.trim())
            .map_err(|e| format!("读取原私钥文件失败: {}", e))?
    };
    let path = Path::new(target);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建目标目录失败: {}", e))?;
        }
    }
    std::fs::write(path, pem.as_bytes())
        .map_err(|e| format!("写入私钥文件失败 {}: {}", target, e))?;
    if include_public_file && !rec.public_key.trim().is_empty() {
        let pub_path = format!("{}.pub", target);
        let _ = std::fs::write(&pub_path, format!("{}\n", rec.public_key.trim()).as_bytes());
    }
    Ok(format!("已导出私钥至 {}", target))
}

pub async fn delete_key(
    state: &AppState,
    key_id: i64,
    unbind_servers: bool,
) -> Result<Vec<i64>, String> {
    let bound = state.db.list_servers_by_ssh_key(key_id)?;
    if !bound.is_empty() && !unbind_servers {
        let names = bound
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return Err(format!(
            "该密钥当前正被以下服务器使用：{}。请先确认解绑后再删除。",
            names
        ));
    }
    let unbound_ids = if !bound.is_empty() {
        state.db.unbind_servers_from_ssh_key(key_id)?
    } else {
        Vec::new()
    };
    for sid in &unbound_ids {
        state.ssh_pool.invalidate(*sid).await;
    }
    state
        .secrets
        .delete_secret(&SecretStore::ssh_key_passphrase(key_id));
    state.db.delete_ssh_key(key_id)?;
    Ok(unbound_ids)
}

// ───────────────────────── 3. 远端 authorized_keys 管理 ─────────────────────────

pub fn validate_linux_username(username: &str) -> Result<String, String> {
    let u = username.trim();
    if u.is_empty() {
        return Ok(String::new());
    }
    if u.len() > 32 {
        return Err(format!("用户名长度超过 32 字符: {}", u));
    }
    let mut chars = u.chars();
    let first_ok = chars
        .next()
        .map(|c| c.is_ascii_lowercase() || c == '_')
        .unwrap_or(false);
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.'));
    if !first_ok || !rest_ok {
        return Err(format!("非法的 Linux 用户名: {}", u));
    }
    Ok(u.to_string())
}

fn validate_authorized_key_options(options: &str) -> Result<String, String> {
    let o = options.trim();
    if o.contains('\n') || o.contains('\r') || o.chars().any(|c| c.is_control()) {
        return Err("authorized_keys 选项不能包含换行或控制字符".to_string());
    }
    Ok(o.to_string())
}

fn is_ssh_key_type_token(tok: &str) -> bool {
    matches!(
        tok,
        "ssh-ed25519"
            | "ssh-rsa"
            | "ssh-dss"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "sk-ssh-ed25519@openssh.com"
            | "sk-ecdsa-sha2-nistp256@openssh.com"
            | "ssh-ed25519-cert-v01@openssh.com"
            | "ssh-rsa-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp256-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp384-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp521-cert-v01@openssh.com"
    )
}

/// 拆分单行 authorized_keys 的 `(options, key_part)`，正确处理 options 双引号内的空格与转义。
fn split_authorized_key_line(line: &str) -> (String, String) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_quotes = false;
    let mut token_start: Option<usize> = None;

    while i <= bytes.len() {
        let ch = if i < bytes.len() { bytes[i] } else { b' ' };
        if in_quotes {
            if ch == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if ch == b'"' {
                in_quotes = false;
            }
            i += 1;
            continue;
        }
        if ch == b'"' {
            if token_start.is_none() {
                token_start = Some(i);
            }
            in_quotes = true;
            i += 1;
            continue;
        }
        if ch == b' ' || ch == b'\t' {
            if let Some(start) = token_start.take() {
                let tok = &line[start..i];
                if is_ssh_key_type_token(tok) {
                    let opts = line[..start].trim().to_string();
                    let key_part = line[start..].trim().to_string();
                    return (opts, key_part);
                }
            }
        } else if token_start.is_none() {
            token_start = Some(i);
        }
        i += 1;
    }

    (String::new(), line.trim().to_string())
}

pub fn parse_authorized_keys_content(
    content: &str,
    local_keys: &[SshKeyRecord],
    current_server_fp: Option<&str>,
) -> Vec<RemoteAuthorizedKeyItem> {
    let mut out = Vec::new();
    for (idx, raw) in content.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (options, key_part) = split_authorized_key_line(trimmed);
        match PublicKey::from_openssh(&key_part) {
            Ok(pk) => {
                let (alg, bits, fp, pub_line) = extract_public_key_meta(&pk);
                let matched = local_keys.iter().find(|k| !k.fingerprint.is_empty() && k.fingerprint == fp);
                let is_current = current_server_fp
                    .map(|cfp| !cfp.is_empty() && cfp == fp)
                    .unwrap_or(false);
                out.push(RemoteAuthorizedKeyItem {
                    line_no: idx + 1,
                    raw_line: trimmed.to_string(),
                    options,
                    algorithm: alg,
                    key_bits: bits,
                    fingerprint: fp,
                    comment: pk.comment().to_string(),
                    public_key: pub_line,
                    valid: true,
                    matched_local_key_id: matched.map(|m| m.id),
                    matched_local_key_name: matched.map(|m| m.name.clone()).unwrap_or_default(),
                    is_current_server_key: is_current,
                });
            }
            Err(_) => {
                out.push(RemoteAuthorizedKeyItem {
                    line_no: idx + 1,
                    raw_line: trimmed.to_string(),
                    options,
                    algorithm: "unknown".to_string(),
                    key_bits: 0,
                    fingerprint: String::new(),
                    comment: String::new(),
                    public_key: key_part,
                    valid: false,
                    matched_local_key_id: None,
                    matched_local_key_name: String::new(),
                    is_current_server_key: false,
                });
            }
        }
    }
    out
}

fn current_server_key_fingerprint(state: &AppState, server: &ServerConfig) -> Option<String> {
    if server.auth_type != "key" {
        return None;
    }
    if let Some(kid) = server.ssh_key_id {
        if let Ok(Some(rec)) = state.db.get_ssh_key(kid) {
            if !rec.fingerprint.is_empty() {
                return Some(rec.fingerprint);
            }
        }
    }
    if !server.key_path.trim().is_empty() {
        if let Ok(pub_txt) = std::fs::read_to_string(format!("{}.pub", server.key_path.trim())) {
            if let Ok(pk) = PublicKey::from_openssh(pub_txt.trim()) {
                return Some(pk.fingerprint(HashAlg::Sha256).to_string());
            }
        }
        if let Ok(priv_txt) = std::fs::read_to_string(server.key_path.trim()) {
            if let Ok(meta) = parse_private_key_material(&priv_txt, None) {
                if !meta.fingerprint.is_empty() {
                    return Some(meta.fingerprint);
                }
            }
        }
    }
    None
}

fn is_strict_mode(mode_str: &str, max_group_other: u32) -> bool {
    let s = mode_str.trim();
    if s.is_empty() {
        return true;
    }
    if let Ok(val) = u32::from_str_radix(s, 8) {
        let group = (val >> 3) & 0o7;
        let other = val & 0o7;
        return (group & max_group_other) == 0 && (other & max_group_other) == 0;
    }
    false
}

fn parse_remote_authorized_raw(
    server_id: i64,
    stdout: &str,
    local_keys: &[SshKeyRecord],
    current_server_fp: Option<&str>,
) -> Result<(RemoteAuthorizedKeysResult, String), String> {
    let mut username = String::new();
    let mut login_user = String::new();
    let mut home_dir = String::new();
    let mut ssh_dir_mode = String::new();
    let mut ssh_dir_owner = String::new();
    let mut ak_mode = String::new();
    let mut ak_owner = String::new();
    let mut content_b64 = String::new();
    let mut in_content = false;

    for line in stdout.lines() {
        if in_content {
            if line == "__AK_END__" {
                in_content = false;
            } else {
                content_b64.push_str(line.trim());
            }
            continue;
        }
        if line == "__AK_BEGIN__" {
            in_content = true;
            continue;
        }
        if let Some(v) = line.strip_prefix("__USER__=") {
            username = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__LOGIN__=") {
            login_user = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__HOME__=") {
            home_dir = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__SSH_MODE__=") {
            ssh_dir_mode = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__SSH_OWNER__=") {
            ssh_dir_owner = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__AK_MODE__=") {
            ak_mode = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__AK_OWNER__=") {
            ak_owner = v.trim().to_string();
        }
    }

    if home_dir.is_empty() {
        return Err(format!("无法获取用户 {} 的主目录（用户可能不存在）", username));
    }

    let content = if content_b64.is_empty() {
        String::new()
    } else {
        let raw = B64
            .decode(&content_b64)
            .map_err(|e| format!("解码远端 authorized_keys 失败: {}", e))?;
        String::from_utf8_lossy(&raw).to_string()
    };

    let mut warnings = Vec::new();
    if !ssh_dir_mode.is_empty() && !is_strict_mode(&ssh_dir_mode, 0o2) {
        warnings.push(format!(".ssh 目录权限过宽 ({})，建议设为 700", ssh_dir_mode));
    }
    if !ssh_dir_owner.is_empty() && !username.is_empty() && ssh_dir_owner != username && ssh_dir_owner != "root" {
        warnings.push(format!(".ssh 属主为 {}，期望 {}", ssh_dir_owner, username));
    }
    if !ak_mode.is_empty() && !is_strict_mode(&ak_mode, 0o2) {
        warnings.push(format!(
            "authorized_keys 权限过宽 ({})，建议设为 600",
            ak_mode
        ));
    }
    if !ak_owner.is_empty() && !username.is_empty() && ak_owner != username && ak_owner != "root" {
        warnings.push(format!(
            "authorized_keys 属主为 {}，期望 {}",
            ak_owner, username
        ));
    }

    let ssh_dir = format!("{}/.ssh", home_dir.trim_end_matches('/'));
    let auth_keys_path = format!("{}/authorized_keys", ssh_dir);
    let items = parse_authorized_keys_content(&content, local_keys, current_server_fp);
    let total_lines = content.lines().count();

    Ok((
        RemoteAuthorizedKeysResult {
            server_id,
            username,
            login_user,
            home_dir,
            ssh_dir,
            auth_keys_path,
            ssh_dir_mode,
            ssh_dir_owner,
            auth_keys_mode: ak_mode,
            auth_keys_owner: ak_owner,
            perms_ok: warnings.is_empty(),
            perms_warning: warnings.join("；"),
            items,
            total_lines,
        },
        content,
    ))
}

pub async fn list_remote_users(
    state: &AppState,
    server_id: i64,
) -> Result<Vec<RemoteUserInfo>, String> {
    let cmd = r#"sh -c '
ME=$(id -un 2>/dev/null || whoami)
echo "__ME__=$ME"
awk -F: '\''($1 == "root" || $3 >= 1000) && $6 ~ /^\// && $7 !~ /(nologin|false)$/ { print $1 "\t" $6 }'\'' /etc/passwd 2>/dev/null | head -n 60 | while IFS=$(printf "\t") read -r u h; do
  has=0
  [ -f "$h/.ssh/authorized_keys" ] && has=1
  echo "__U__=$u	$h	$has"
done
'"#;
    let res = run_ssh_ops_with_timeout(state, server_id, cmd, "ssh_key", false, SSH_TIMEOUT_FAST)
        .await?;
    let mut login_user = String::new();
    let mut out = Vec::new();
    for line in res.stdout.lines() {
        if let Some(v) = line.strip_prefix("__ME__=") {
            login_user = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__U__=") {
            let parts: Vec<&str> = v.split('\t').collect();
            if parts.len() >= 3 {
                let uname = parts[0].trim().to_string();
                out.push(RemoteUserInfo {
                    is_login_user: uname == login_user,
                    username: uname,
                    home_dir: parts[1].trim().to_string(),
                    has_authorized_keys: parts[2].trim() == "1",
                });
            }
        }
    }
    if !login_user.is_empty() && !out.iter().any(|u| u.username == login_user) {
        out.insert(
            0,
            RemoteUserInfo {
                username: login_user.clone(),
                home_dir: String::new(),
                is_login_user: true,
                has_authorized_keys: false,
            },
        );
    }
    out.sort_by(|a, b| {
        b.is_login_user
            .cmp(&a.is_login_user)
            .then_with(|| (a.username != "root").cmp(&(b.username != "root")))
            .then_with(|| a.username.cmp(&b.username))
    });
    Ok(out)
}

async fn fetch_remote_authorized_with_content(
    state: &AppState,
    server_id: i64,
    username: &str,
) -> Result<(RemoteAuthorizedKeysResult, String), String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let target_user = validate_linux_username(username)?;
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let script = format!(
        r#"sh -c '
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
echo "__LOGIN__=$LOGIN"
echo "__USER__=$TARGET"
echo "__HOME__=$HOME_DIR"
if [ -z "$HOME_DIR" ]; then exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
AK="$SSH_DIR/authorized_keys"
if [ -d "$SSH_DIR" ]; then
  echo "__SSH_MODE__=$(stat -c "%a" "$SSH_DIR" 2>/dev/null || stat -f "%Lp" "$SSH_DIR" 2>/dev/null)"
  echo "__SSH_OWNER__=$(stat -c "%U" "$SSH_DIR" 2>/dev/null || stat -f "%Su" "$SSH_DIR" 2>/dev/null)"
fi
if [ -f "$AK" ]; then
  if [ ! -r "$AK" ]; then echo "__NO_READ__=1"; exit 3; fi
  echo "__AK_MODE__=$(stat -c "%a" "$AK" 2>/dev/null || stat -f "%Lp" "$AK" 2>/dev/null)"
  echo "__AK_OWNER__=$(stat -c "%U" "$AK" 2>/dev/null || stat -f "%Su" "$AK" 2>/dev/null)"
  echo "__AK_BEGIN__"
  base64 < "$AK" 2>/dev/null
  echo "__AK_END__"
fi
'"#,
        user_expr = user_expr
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", false, SSH_TIMEOUT_FAST)
            .await?;
    if res.stdout.contains("__NO_READ__=1") {
        return Err(format!(
            "当前 SSH 账号无权读取目标用户 {} 的 authorized_keys（请使用 root 登录或切换到本人账号）",
            if target_user.is_empty() {
                srv.username.as_str()
            } else {
                target_user.as_str()
            }
        ));
    }
    let local_keys = state.db.list_ssh_keys().unwrap_or_default();
    let current_fp = current_server_key_fingerprint(state, &srv);
    parse_remote_authorized_raw(server_id, &res.stdout, &local_keys, current_fp.as_deref())
}

pub async fn list_remote_authorized_keys(
    state: &AppState,
    server_id: i64,
    username: &str,
) -> Result<RemoteAuthorizedKeysResult, String> {
    let (info, _) = fetch_remote_authorized_with_content(state, server_id, username).await?;
    Ok(info)
}

async fn write_remote_authorized_keys_atomic(
    state: &AppState,
    server_id: i64,
    target_user: &str,
    new_content: &str,
    audit_cmd_label: &str,
) -> Result<(), String> {
    let clean_user = validate_linux_username(target_user)?;
    let user_expr = if clean_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&clean_user)
    };
    let b64 = B64.encode(new_content.as_bytes());
    let ts = Utc::now().timestamp();
    let script = format!(
        r#"sh -c '
set -e
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
if [ "$TARGET" != "$LOGIN" ] && [ "$(id -u)" != "0" ]; then
  echo "非 root 账号无权修改用户 $TARGET 的 authorized_keys" >&2
  exit 13
fi
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
AK="$SSH_DIR/authorized_keys"
TMP="$SSH_DIR/.authorized_keys.tmp.{ts}.$$"
mkdir -p "$SSH_DIR"
chmod 700 "$SSH_DIR"
if [ -f "$AK" ]; then cp -p "$AK" "$AK.bak.{ts}"; fi
printf "%s" {b64} | base64 -d > "$TMP"
chmod 600 "$TMP"
if [ "$(id -u)" = "0" ]; then
  GRP=$(id -gn "$TARGET" 2>/dev/null || echo "$TARGET")
  chown "$TARGET:$GRP" "$SSH_DIR" "$TMP"
fi
mv -f "$TMP" "$AK"
'"#,
        user_expr = user_expr,
        ts = ts,
        b64 = shell_quote_posix(&b64)
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", true, SSH_TIMEOUT_FAST)
            .await?;
    if res.exit_code != 0 {
        let detail = if !res.stderr.trim().is_empty() {
            res.stderr.trim()
        } else {
            res.stdout.trim()
        };
        return Err(format!("写入远端 authorized_keys 失败 ({}): {}", audit_cmd_label, detail));
    }
    Ok(())
}

pub async fn add_remote_authorized_key(
    state: &AppState,
    server_id: i64,
    username: &str,
    public_key: &str,
    options: &str,
) -> Result<(bool, String), String> {
    let pk = PublicKey::from_openssh(public_key.trim())
        .map_err(|e| format!("公钥格式无效，请粘贴标准的 OpenSSH 公钥（如 ssh-ed25519 AAAA...）: {}", e))?;
    let (_, _, fp, normalized_pub) = extract_public_key_meta(&pk);
    let clean_opts = validate_authorized_key_options(options)?;

    let (current, old_content) = fetch_remote_authorized_with_content(state, server_id, username).await?;
    if current.items.iter().any(|it| it.valid && it.fingerprint == fp) {
        return Ok((true, format!("公钥已存在于 {}（指纹 {}），无需重复写入", current.auth_keys_path, fp)));
    }

    let line = if clean_opts.is_empty() {
        normalized_pub
    } else {
        format!("{} {}", clean_opts, normalized_pub)
    };
    let mut next = old_content;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&line);
    next.push('\n');

    let label = format!("add {} -> {}", fp, current.auth_keys_path);
    write_remote_authorized_keys_atomic(state, server_id, &current.username, &next, &label).await?;
    Ok((false, format!("已授权写入 {}（指纹 {}）", current.auth_keys_path, fp)))
}

pub async fn remove_remote_authorized_key(
    state: &AppState,
    server_id: i64,
    username: &str,
    line_no: usize,
    expected_fingerprint: &str,
) -> Result<String, String> {
    if line_no == 0 {
        return Err("无效的公钥行号".to_string());
    }
    let (current, old_content) = fetch_remote_authorized_with_content(state, server_id, username).await?;
    let target = current
        .items
        .iter()
        .find(|it| it.line_no == line_no)
        .ok_or_else(|| "目标公钥行不存在（文件可能已被其他会话修改，请刷新后重试）".to_string())?;
    if !expected_fingerprint.trim().is_empty() && target.fingerprint != expected_fingerprint.trim() {
        return Err("目标行指纹已变更（文件可能已被其他会话修改，请刷新后重试）".to_string());
    }

    let mut kept: Vec<&str> = Vec::new();
    for (idx, line) in old_content.lines().enumerate() {
        if idx + 1 != line_no {
            kept.push(line);
        }
    }
    let next = if kept.is_empty() {
        String::new()
    } else {
        let mut s = kept.join("\n");
        s.push('\n');
        s
    };
    let fp_label = if target.fingerprint.is_empty() {
        format!("line:{}", line_no)
    } else {
        target.fingerprint.clone()
    };
    let label = format!("remove {} from {}", fp_label, current.auth_keys_path);
    write_remote_authorized_keys_atomic(state, server_id, &current.username, &next, &label).await?;
    Ok(format!("已从 {} 撤销公钥 ({})", current.auth_keys_path, fp_label))
}

pub async fn fix_remote_ssh_perms(
    state: &AppState,
    server_id: i64,
    username: &str,
) -> Result<String, String> {
    let clean_user = validate_linux_username(username)?;
    let user_expr = if clean_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&clean_user)
    };
    let script = format!(
        r#"sh -c '
set -e
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
if [ "$TARGET" != "$LOGIN" ] && [ "$(id -u)" != "0" ]; then
  echo "非 root 账号无权修复用户 $TARGET 的 SSH 目录权限" >&2
  exit 13
fi
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
AK="$SSH_DIR/authorized_keys"
mkdir -p "$SSH_DIR"
chmod 700 "$SSH_DIR"
if [ -f "$AK" ]; then chmod 600 "$AK"; fi
if [ "$(id -u)" = "0" ]; then
  GRP=$(id -gn "$TARGET" 2>/dev/null || echo "$TARGET")
  chown "$TARGET:$GRP" "$SSH_DIR"
  if [ -f "$AK" ]; then chown "$TARGET:$GRP" "$AK"; fi
fi
echo "OK:$SSH_DIR"
'"#,
        user_expr = user_expr
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", true, SSH_TIMEOUT_FAST)
            .await?;
    if res.exit_code != 0 {
        return Err(format!("修复 SSH 权限失败: {}", res.stderr.trim()));
    }
    Ok("已修复 .ssh (700) 与 authorized_keys (600) 权限及属主".to_string())
}

// ───────────────────────── 4. 批量分发与自动验证切换 ─────────────────────────

pub async fn deploy_key_to_servers(
    state: &AppState,
    input: SshKeyDeployInput,
) -> Result<Vec<SshKeyDeployServerResult>, String> {
    let key_rec = state
        .db
        .get_ssh_key(input.key_id)?
        .ok_or_else(|| "所选 SSH 密钥不存在".to_string())?;
    if key_rec.public_key.trim().is_empty() {
        return Err("所选密钥缺少公钥内容，无法分发".to_string());
    }
    if input.server_ids.is_empty() {
        return Err("请至少选择一台目标服务器".to_string());
    }

    let mut results = Vec::with_capacity(input.server_ids.len());
    for srv_id in input.server_ids {
        let Some(srv) = state.db.get_server(srv_id).ok().flatten() else {
            results.push(SshKeyDeployServerResult {
                server_id: srv_id,
                server_name: format!("#{}", srv_id),
                remote_user: input.remote_user.clone(),
                ok: false,
                already_present: false,
                switched_auth: false,
                verified: false,
                message: "服务器节点不存在".to_string(),
            });
            continue;
        };
        let target_user = if input.remote_user.trim().is_empty() {
            srv.username.clone()
        } else {
            input.remote_user.trim().to_string()
        };

        let add_res = add_remote_authorized_key(
            state,
            srv_id,
            &target_user,
            &key_rec.public_key,
            &input.options,
        )
        .await;

        let (already_present, mut msg) = match add_res {
            Ok((existed, m)) => (existed, m),
            Err(e) => {
                results.push(SshKeyDeployServerResult {
                    server_id: srv_id,
                    server_name: srv.name,
                    remote_user: target_user,
                    ok: false,
                    already_present: false,
                    switched_auth: false,
                    verified: false,
                    message: e,
                });
                continue;
            }
        };

        let mut verified = false;
        let mut switched = false;
        let can_switch = input.switch_auth_after_verify && target_user == srv.username;
        if can_switch {
            let mut probe_srv = srv.clone();
            probe_srv.auth_type = "key".to_string();
            probe_srv.ssh_key_id = Some(input.key_id);
            match state.resolve_server_auth(&probe_srv, None) {
                Ok(auth) => {
                    let test_res = SshPool::test_connection(&probe_srv, &auth).await;
                    if test_res.ok {
                        verified = true;
                        match state.db.update_server_ssh_key_auth(srv_id, input.key_id) {
                            Ok(()) => {
                                switched = true;
                                state.ssh_pool.invalidate(srv_id).await;
                                if let Ok(mut rt) = state.runtimes.write() {
                                    rt.remove(&srv_id);
                                }
                                msg = format!(
                                    "{}；已实测密钥握手成功 ({}ms) 并切换为密钥认证",
                                    msg, test_res.latency_ms
                                );
                            }
                            Err(e) => {
                                msg = format!("{}；密钥握手成功但更新配置失败: {}", msg, e);
                            }
                        }
                    } else {
                        msg = format!(
                            "{}；但使用新密钥测试登录失败，已保留原认证方式：{}",
                            msg, test_res.message
                        );
                    }
                }
                Err(e) => {
                    msg = format!(
                        "{}；无法加载私钥验证握手（可能尚未保存口令），已保留原认证方式：{}",
                        msg, e
                    );
                }
            }
        } else if input.switch_auth_after_verify && target_user != srv.username {
            msg = format!(
                "{}（分发用户 {} 与服务器登录用户 {} 不同，未自动切换认证方式）",
                msg, target_user, srv.username
            );
        }

        results.push(SshKeyDeployServerResult {
            server_id: srv_id,
            server_name: srv.name,
            remote_user: target_user,
            ok: true,
            already_present,
            switched_auth: switched,
            verified,
            message: msg,
        });
    }

    Ok(results)
}

// ───────────────────────── 5. 远端 sshd 安全巡检与受控加固 ─────────────────────────

pub fn parse_sshd_effective_map(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c.is_whitespace());
        let k = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let v = parts.next().unwrap_or("").trim().to_string();
        if !k.is_empty() && !v.is_empty() {
            // OpenSSH 首条命中优先（sshd -T 本身已展开为唯一生效值）
            map.entry(k).or_insert(v);
        }
    }
    map
}

fn build_sshd_findings(
    pubkey: &str,
    password: &str,
    permit_root: &str,
    ak_count: usize,
    server_using_key_auth: bool,
) -> Vec<SshdSecurityItem> {
    let mut findings = Vec::new();
    let pk_lower = pubkey.to_ascii_lowercase();
    let pw_lower = password.to_ascii_lowercase();
    let root_lower = permit_root.to_ascii_lowercase();

    if pk_lower == "no" {
        findings.push(SshdSecurityItem {
            level: "danger".to_string(),
            title: "公钥认证已关闭".to_string(),
            detail: "PubkeyAuthentication 为 no，导致所有 SSH 密钥均无法登录。建议先开启公钥认证。".to_string(),
        });
    } else if pk_lower == "yes" {
        findings.push(SshdSecurityItem {
            level: "ok".to_string(),
            title: "公钥认证已启用".to_string(),
            detail: "PubkeyAuthentication 当前为 yes。".to_string(),
        });
    }

    if pw_lower == "yes" && ak_count > 0 && server_using_key_auth {
        findings.push(SshdSecurityItem {
            level: "warn".to_string(),
            title: "密码登录仍处于开启状态".to_string(),
            detail: format!(
                "当前用户已配置 {} 把授权公钥且本客户端已启用密钥认证，可考虑关闭 PasswordAuthentication 降低暴力破解风险。",
                ak_count
            ),
        });
    } else if pw_lower == "yes" {
        findings.push(SshdSecurityItem {
            level: "warn".to_string(),
            title: "密码登录开启（请勿贸然关闭）".to_string(),
            detail: "当前客户端尚未切换为密钥认证或远端缺少授权公钥，请先完成密钥分发与登录验证后再关闭密码登录。".to_string(),
        });
    } else if pw_lower == "no" {
        findings.push(SshdSecurityItem {
            level: "ok".to_string(),
            title: "已禁用密码登录".to_string(),
            detail: "PasswordAuthentication 当前为 no，仅允许密钥等强认证方式登录。".to_string(),
        });
    }

    if root_lower == "yes" {
        findings.push(SshdSecurityItem {
            level: "warn".to_string(),
            title: "PermitRootLogin 允许密码登录".to_string(),
            detail: "建议在确认密钥登录稳定后改为 prohibit-password（仅允许 Root 密钥登录）。".to_string(),
        });
    } else if root_lower == "prohibit-password" || root_lower == "without-password" {
        findings.push(SshdSecurityItem {
            level: "ok".to_string(),
            title: "Root 仅允许密钥登录".to_string(),
            detail: format!("PermitRootLogin 当前为 {}。", permit_root),
        });
    } else if root_lower == "no" {
        findings.push(SshdSecurityItem {
            level: "ok".to_string(),
            title: "已禁止 Root 直接 SSH 登录".to_string(),
            detail: "PermitRootLogin 当前为 no。".to_string(),
        });
    }

    findings
}

pub async fn inspect_sshd(state: &AppState, server_id: i64) -> Result<SshdSecurityStatus, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let cmd = r#"sh -c '
echo "__UID__=$(id -u)"
if grep -Eq "^[[:space:]]*Include[[:space:]]+/etc/ssh/sshd_config\.d/" /etc/ssh/sshd_config 2>/dev/null; then
  echo "__DROPIN__=1"
else
  echo "__DROPIN__=0"
fi
if [ -x /usr/sbin/sshd ] || command -v sshd >/dev/null 2>&1; then
  SSHD_BIN=$(command -v sshd || echo /usr/sbin/sshd)
  if OUT=$("$SSHD_BIN" -T 2>/dev/null); then
    echo "__SRC__=sshd -T"
    echo "$OUT" | grep -Ei "^(port|pubkeyauthentication|passwordauthentication|permitrootlogin|authorizedkeysfile|maxauthtries|allowtcpforwarding|x11forwarding) "
    exit 0
  fi
fi
echo "__SRC__=sshd_config"
cat /etc/ssh/sshd_config.d/*.conf /etc/ssh/sshd_config 2>/dev/null | grep -Ei "^[[:space:]]*(port|pubkeyauthentication|passwordauthentication|permitrootlogin|authorizedkeysfile|maxauthtries|allowtcpforwarding|x11forwarding)[[:space:]]+"
'"#;
    let res =
        run_ssh_ops_with_timeout(state, server_id, cmd, "ssh_key", false, SSH_TIMEOUT_FAST).await?;
    let mut is_root = false;
    let mut uses_dropin = false;
    let mut source = "sshd_config".to_string();
    let mut cfg_lines = Vec::new();
    for line in res.stdout.lines() {
        if let Some(v) = line.strip_prefix("__UID__=") {
            is_root = v.trim() == "0";
        } else if let Some(v) = line.strip_prefix("__DROPIN__=") {
            uses_dropin = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("__SRC__=") {
            source = v.trim().to_string();
        } else {
            cfg_lines.push(line);
        }
    }
    let map = parse_sshd_effective_map(&cfg_lines.join("\n"));
    let port = map.get("port").cloned().unwrap_or_else(|| srv.port.to_string());
    let pubkey_authentication = map
        .get("pubkeyauthentication")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let password_authentication = map
        .get("passwordauthentication")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let permit_root_login = map
        .get("permitrootlogin")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let authorized_keys_file = map
        .get("authorizedkeysfile")
        .cloned()
        .unwrap_or_else(|| ".ssh/authorized_keys".to_string());
    let max_auth_tries = map
        .get("maxauthtries")
        .cloned()
        .unwrap_or_else(|| "-".to_string());
    let allow_tcp_forwarding = map
        .get("allowtcpforwarding")
        .cloned()
        .unwrap_or_else(|| "-".to_string());
    let x11_forwarding = map
        .get("x11forwarding")
        .cloned()
        .unwrap_or_else(|| "-".to_string());

    let ak_count = list_remote_authorized_keys(state, server_id, "")
        .await
        .map(|r| r.items.iter().filter(|i| i.valid).count())
        .unwrap_or(0);
    let server_using_key_auth = srv.auth_type == "key";
    let findings = build_sshd_findings(
        &pubkey_authentication,
        &password_authentication,
        &permit_root_login,
        ak_count,
        server_using_key_auth,
    );

    Ok(SshdSecurityStatus {
        server_id,
        source,
        can_edit: is_root,
        edit_block_reason: if is_root {
            String::new()
        } else {
            "当前 SSH 登录账号非 root，仅支持只读巡检；如需修改 sshd 策略请使用 root 账号连接。".to_string()
        },
        port,
        pubkey_authentication,
        password_authentication,
        permit_root_login,
        authorized_keys_file,
        max_auth_tries,
        allow_tcp_forwarding,
        x11_forwarding,
        uses_dropin_dir: uses_dropin,
        authorized_keys_count: ak_count,
        server_using_key_auth,
        findings,
    })
}

pub async fn update_sshd_policy(
    state: &AppState,
    input: SshdPolicyUpdateInput,
) -> Result<SshdPolicyUpdateResult, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let current = inspect_sshd(state, input.server_id).await?;
    if !current.can_edit {
        return Err(current.edit_block_reason);
    }

    let mut updates: Vec<(String, String)> = Vec::new();
    if let Some(pk) = input.pubkey_authentication {
        updates.push((
            "PubkeyAuthentication".to_string(),
            if pk { "yes" } else { "no" }.to_string(),
        ));
    }
    if let Some(pw) = input.password_authentication {
        updates.push((
            "PasswordAuthentication".to_string(),
            if pw { "yes" } else { "no" }.to_string(),
        ));
    }
    if let Some(ref root_mode) = input.permit_root_login {
        let rm = root_mode.trim().to_ascii_lowercase();
        if !matches!(rm.as_str(), "yes" | "prohibit-password" | "no") {
            return Err(format!("不支持的 PermitRootLogin 取值: {}", root_mode));
        }
        updates.push(("PermitRootLogin".to_string(), rm));
    }
    if updates.is_empty() {
        return Err("未指定任何需要调整的 sshd 策略项".to_string());
    }

    // 防自锁前置校验：关闭密码登录或收紧 Root 登录前，必须确保密钥登录实测可通
    let tightening_password = input.password_authentication == Some(false);
    let tightening_root = matches!(
        input.permit_root_login.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("prohibit-password") | Some("no")
    );
    let disabling_pubkey = input.pubkey_authentication == Some(false);

    if disabling_pubkey && current.server_using_key_auth {
        return Err("防自锁拦截：当前节点正使用 SSH 密钥登录，禁止关闭 PubkeyAuthentication".to_string());
    }

    if tightening_password || tightening_root {
        let effective_pubkey = match input.pubkey_authentication {
            Some(v) => v,
            None => current.pubkey_authentication.eq_ignore_ascii_case("yes"),
        };
        if !effective_pubkey {
            return Err("防自锁拦截：请先开启 PubkeyAuthentication，再收紧密码或 Root 登录策略".to_string());
        }
        if !current.server_using_key_auth {
            return Err("防自锁拦截：请先将本节点切换为 SSH 密钥认证并验证连通后，再收紧密码/Root 策略".to_string());
        }
        if current.authorized_keys_count == 0 {
            return Err("防自锁拦截：远端当前登录用户的 authorized_keys 中没有任何有效公钥，已拒绝收紧策略".to_string());
        }
        let auth = state.resolve_server_auth(&srv, None)?;
        let verify = SshPool::test_connection(&srv, &auth).await;
        if !verify.ok {
            return Err(format!(
                "防自锁拦截：执行策略修改前实测密钥握手失败，已取消操作：{}",
                verify.message
            ));
        }
    }

    let ts = Utc::now().timestamp();
    let (config_path, backup_path, script) = if current.uses_dropin_dir {
        let target = "/etc/ssh/sshd_config.d/01-serverops-ssh.conf".to_string();
        let backup = format!("/etc/ssh/sshd_config.d/.01-serverops-ssh.conf.bak.{}", ts);
        let mut lines = vec!["# Managed by ServerOps (01- prefix ensures priority before 50-cloud-init.conf)".to_string()];
        for (k, v) in &updates {
            lines.push(format!("{} {}", k, v));
        }
        let body = format!("{}\n", lines.join("\n"));
        let b64 = B64.encode(body.as_bytes());
        let sc = format!(
            r#"sh -c '
set -e
SSHD_BIN=$(command -v sshd || echo /usr/sbin/sshd)
TARGET={target}
BAK={backup}
HAD_OLD=0
if [ -f "$TARGET" ]; then cp -p "$TARGET" "$BAK"; HAD_OLD=1; fi
printf "%s" {b64} | base64 -d > "$TARGET"
chmod 600 "$TARGET"
if ! TEST_OUT=$("$SSHD_BIN" -t 2>&1); then
  if [ "$HAD_OLD" = "1" ]; then mv -f "$BAK" "$TARGET"; else rm -f "$TARGET"; fi
  echo "__ROLLBACK__=1"
  echo "$TEST_OUT"
  exit 10
fi
echo "__TEST_OK__=1"
if systemctl reload sshd 2>/dev/null || systemctl reload ssh 2>/dev/null || service ssh reload 2>/dev/null || service sshd reload 2>/dev/null; then
  echo "__RELOAD__=1"
else
  echo "__RELOAD__=0"
fi
'"#,
            target = shell_quote_posix(&target),
            backup = shell_quote_posix(&backup),
            b64 = shell_quote_posix(&b64)
        );
        (target, backup, sc)
    } else {
        let target = "/etc/ssh/sshd_config".to_string();
        let backup = format!("/etc/ssh/sshd_config.serverops.bak.{}", ts);
        let mut header_lines = Vec::new();
        let mut grep_keys = Vec::new();
        for (k, v) in &updates {
            header_lines.push(format!("{} {}", k, v));
            grep_keys.push(k.to_ascii_lowercase());
        }
        let header_b64 = B64.encode(format!("# Managed by ServerOps\n{}\n", header_lines.join("\n")).as_bytes());
        let pattern = format!("^[[:space:]]*({})[[:space:]]+", grep_keys.join("|"));
        let sc = format!(
            r#"sh -c '
set -e
SSHD_BIN=$(command -v sshd || echo /usr/sbin/sshd)
TARGET={target}
BAK={backup}
cp -p "$TARGET" "$BAK"
TMP="/etc/ssh/.sshd_config.tmp.{ts}.$$"
printf "%s" {header_b64} | base64 -d > "$TMP"
grep -Eiv {pattern} "$TARGET" >> "$TMP" || true
chmod 600 "$TMP"
mv -f "$TMP" "$TARGET"
if ! TEST_OUT=$("$SSHD_BIN" -t 2>&1); then
  cp -p "$BAK" "$TARGET"
  echo "__ROLLBACK__=1"
  echo "$TEST_OUT"
  exit 10
fi
echo "__TEST_OK__=1"
if systemctl reload sshd 2>/dev/null || systemctl reload ssh 2>/dev/null || service ssh reload 2>/dev/null || service sshd reload 2>/dev/null; then
  echo "__RELOAD__=1"
else
  echo "__RELOAD__=0"
fi
'"#,
            target = shell_quote_posix(&target),
            backup = shell_quote_posix(&backup),
            ts = ts,
            header_b64 = shell_quote_posix(&header_b64),
            pattern = shell_quote_posix(&pattern)
        );
        (target, backup, sc)
    };

    let res =
        run_ssh_ops_with_timeout(state, input.server_id, &script, "ssh_key", true, 35).await?;
    let rolled_back = res.stdout.contains("__ROLLBACK__=1");
    let reloaded = res.stdout.contains("__RELOAD__=1");
    let ok = res.exit_code == 0 && res.stdout.contains("__TEST_OK__=1");

    let cleaned_out = res
        .stdout
        .lines()
        .filter(|l| !l.starts_with("__"))
        .collect::<Vec<_>>()
        .join("\n");
    let test_out = if !cleaned_out.is_empty() {
        cleaned_out
    } else {
        res.stderr.trim().to_string()
    };

    let message = if ok {
        if reloaded {
            format!("已写入 {}，sshd -t 校验通过并已平滑重载 sshd（不会断开当前会话）", config_path)
        } else {
            format!("已写入 {} 且 sshd -t 校验通过，但自动 reload 失败，请手动执行 systemctl reload sshd", config_path)
        }
    } else if rolled_back {
        format!("sshd -t 语法校验失败，已自动回滚原配置：{}", test_out)
    } else {
        format!("修改 sshd 配置失败：{}", test_out)
    };

    Ok(SshdPolicyUpdateResult {
        ok,
        message,
        config_path,
        backup_path,
        reloaded,
        sshd_test_output: test_out,
    })
}

// ───────────────────────── 6. 远端 ~/.ssh/ 密钥对扫描管理与旧配置纳管 ─────────────────────────

pub fn validate_remote_key_filename(raw: &str) -> Result<String, String> {
    let fname = validate_local_key_filename(raw)?;
    let lower = fname.to_ascii_lowercase();
    if lower == "config"
        || lower == "environment"
        || lower == "rc"
        || lower.starts_with("authorized_keys")
        || lower.starts_with("known_hosts")
        || lower.ends_with(".pub")
    {
        return Err(format!("密钥文件名不可使用保留名称或 .pub 后缀: {}", fname));
    }
    Ok(fname)
}

fn record_sanitized_audit(state: &AppState, server_id: i64, command: String, exit_code: i32, preview: String) {
    let server_name = state
        .db
        .get_server(server_id)
        .ok()
        .flatten()
        .map(|s| s.name)
        .unwrap_or_else(|| format!("#{}", server_id));
    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id,
        server_name,
        source: "ssh_key".to_string(),
        command,
        exit_code,
        output_preview: preview.chars().take(400).collect(),
        executed_at: Utc::now().timestamp(),
    });
}

fn is_strict_private_key_mode(mode_str: &str) -> bool {
    let s = mode_str.trim();
    if s.is_empty() {
        return true;
    }
    match u32::from_str_radix(s, 8) {
        Ok(val) => (val & 0o077) == 0,
        Err(_) => false,
    }
}

pub fn parse_remote_keypairs_raw(
    server_id: i64,
    stdout: &str,
    local_keys: &[SshKeyRecord],
) -> Result<RemoteKeyPairsResult, String> {
    let mut username = String::new();
    let mut login_user = String::new();
    let mut home_dir = String::new();
    let mut ssh_dir_mode = String::new();
    let mut ssh_dir_owner = String::new();

    struct RawRemoteFile {
        name: String,
        mode: String,
        owner: String,
        b64: String,
    }

    let mut files: Vec<RawRemoteFile> = Vec::new();
    let mut cur: Option<RawRemoteFile> = None;

    for line in stdout.lines() {
        if let Some(ref mut f) = cur {
            if line == "__FILE_END__" {
                files.push(cur.take().unwrap());
            } else {
                f.b64.push_str(line.trim());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("__FILE_BEGIN__\t") {
            let parts: Vec<&str> = rest.split('\t').collect();
            let name = parts.first().copied().unwrap_or("").trim().to_string();
            let mode = parts.get(1).copied().unwrap_or("").trim().to_string();
            let owner = parts.get(2).copied().unwrap_or("").trim().to_string();
            if !name.is_empty() {
                cur = Some(RawRemoteFile {
                    name,
                    mode,
                    owner,
                    b64: String::new(),
                });
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("__USER__=") {
            username = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__LOGIN__=") {
            login_user = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__HOME__=") {
            home_dir = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__SSH_MODE__=") {
            ssh_dir_mode = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("__SSH_OWNER__=") {
            ssh_dir_owner = v.trim().to_string();
        }
    }

    if home_dir.is_empty() {
        return Err(format!("无法获取用户 {} 的主目录（用户可能不存在）", username));
    }

    let ssh_dir = format!("{}/.ssh", home_dir.trim_end_matches('/'));
    let mut pairs: BTreeMap<String, RemoteKeyPairItem> = BTreeMap::new();

    for rf in files {
        let is_pub = rf.name.ends_with(".pub");
        let base_name = if is_pub {
            rf.name.trim_end_matches(".pub").to_string()
        } else {
            rf.name.clone()
        };
        if base_name.is_empty() {
            continue;
        }

        let decoded_bytes = match B64.decode(&rf.b64) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&decoded_bytes).to_string();

        let entry = pairs.entry(base_name.clone()).or_insert_with(|| RemoteKeyPairItem {
            name: base_name.clone(),
            private_path: format!("{}/{}", ssh_dir, base_name),
            public_path: format!("{}/{}.pub", ssh_dir, base_name),
            has_private: false,
            has_public: false,
            private_mode: String::new(),
            public_mode: String::new(),
            owner: rf.owner.clone(),
            algorithm: String::new(),
            key_bits: 0,
            fingerprint: String::new(),
            comment: String::new(),
            public_key: String::new(),
            is_encrypted: false,
            perms_ok: true,
            perms_warning: String::new(),
            matched_local_key_id: None,
            matched_local_key_name: String::new(),
            parse_error: String::new(),
        });

        if is_pub {
            entry.has_public = true;
            entry.public_mode = rf.mode;
            if entry.owner.is_empty() {
                entry.owner = rf.owner;
            }
            match PublicKey::from_openssh(text.trim()) {
                Ok(pk) => {
                    let (alg, bits, fp, pub_line) = extract_public_key_meta(&pk);
                    entry.algorithm = alg;
                    entry.key_bits = bits;
                    entry.fingerprint = fp;
                    entry.comment = pk.comment().to_string();
                    entry.public_key = pub_line;
                    entry.parse_error.clear();
                }
                Err(e) => {
                    if entry.fingerprint.is_empty() {
                        entry.parse_error = format!("公钥解析失败: {}", e);
                    }
                }
            }
        } else {
            entry.has_private = true;
            entry.private_mode = rf.mode;
            entry.owner = rf.owner;
            if is_likely_encrypted_pem(&text) {
                entry.is_encrypted = true;
            }
            match parse_private_key_material(&text, None) {
                Ok(meta) => {
                    entry.is_encrypted = entry.is_encrypted || meta.is_encrypted;
                    if entry.fingerprint.is_empty() {
                        entry.algorithm = meta.algorithm;
                        entry.key_bits = meta.key_bits;
                        entry.fingerprint = meta.fingerprint;
                        entry.comment = meta.comment;
                        entry.public_key = meta.public_key;
                        entry.parse_error.clear();
                    }
                }
                Err(e) => {
                    if entry.fingerprint.is_empty() {
                        entry.parse_error = e;
                    }
                }
            }
        }
    }

    let mut items: Vec<RemoteKeyPairItem> = pairs
        .into_values()
        .map(|mut item| {
            let mut warns = Vec::new();
            if item.has_private && !is_strict_private_key_mode(&item.private_mode) {
                warns.push(format!(
                    "私钥权限过宽 ({})，SSH 会拒绝使用，建议修复为 600",
                    item.private_mode
                ));
            }
            if item.has_private
                && !item.owner.is_empty()
                && !username.is_empty()
                && item.owner != username
                && item.owner != "root"
            {
                warns.push(format!("私钥属主为 {}，期望 {}", item.owner, username));
            }
            item.perms_ok = warns.is_empty();
            item.perms_warning = warns.join("；");

            if !item.fingerprint.is_empty() {
                if let Some(matched) = local_keys
                    .iter()
                    .find(|k| !k.fingerprint.is_empty() && k.fingerprint == item.fingerprint)
                {
                    item.matched_local_key_id = Some(matched.id);
                    item.matched_local_key_name = matched.name.clone();
                }
            }
            item
        })
        .collect();

    let rank = |name: &str| -> u8 {
        match name {
            "id_ed25519" => 0,
            "id_rsa" => 1,
            "id_ecdsa" => 2,
            _ => 10,
        }
    };
    items.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)).then_with(|| a.name.cmp(&b.name)));

    Ok(RemoteKeyPairsResult {
        server_id,
        username,
        login_user,
        home_dir,
        ssh_dir,
        ssh_dir_mode,
        ssh_dir_owner,
        items,
    })
}

pub async fn list_remote_keypairs(
    state: &AppState,
    server_id: i64,
    username: &str,
) -> Result<RemoteKeyPairsResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let target_user = validate_linux_username(username)?;
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let script = format!(
        r#"sh -c '
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
echo "__LOGIN__=$LOGIN"
echo "__USER__=$TARGET"
echo "__HOME__=$HOME_DIR"
if [ -z "$HOME_DIR" ]; then exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
if [ ! -d "$SSH_DIR" ]; then exit 0; fi
if [ ! -r "$SSH_DIR" ]; then echo "__NO_READ__=1"; exit 3; fi
echo "__SSH_MODE__=$(stat -c "%a" "$SSH_DIR" 2>/dev/null || stat -f "%Lp" "$SSH_DIR" 2>/dev/null)"
echo "__SSH_OWNER__=$(stat -c "%U" "$SSH_DIR" 2>/dev/null || stat -f "%Su" "$SSH_DIR" 2>/dev/null)"
COUNT=0
for f in "$SSH_DIR"/*; do
  [ -f "$f" ] || continue
  [ -r "$f" ] || continue
  NAME=$(basename "$f")
  LOWER=$(printf "%s" "$NAME" | tr "[:upper:]" "[:lower:]")
  case "$LOWER" in
    config|environment|rc|known_hosts*|authorized_keys*|*.bak*|*.tmp*|*.log) continue ;;
  esac
  SZ=$(wc -c < "$f" 2>/dev/null || echo 0)
  if [ "$SZ" -gt 32768 ] || [ "$SZ" -eq 0 ]; then continue; fi
  KEEP=0
  case "$LOWER" in
    *.pub) KEEP=1 ;;
    *)
      if grep -qE "PRIVATE KEY-----|^PuTTY-User-Key-File-" "$f" 2>/dev/null; then KEEP=1; fi
      ;;
  esac
  if [ "$KEEP" != "1" ]; then continue; fi
  COUNT=$((COUNT + 1))
  if [ "$COUNT" -gt 64 ]; then break; fi
  MODE=$(stat -c "%a" "$f" 2>/dev/null || stat -f "%Lp" "$f" 2>/dev/null)
  OWNER=$(stat -c "%U" "$f" 2>/dev/null || stat -f "%Su" "$f" 2>/dev/null)
  printf "__FILE_BEGIN__\t%s\t%s\t%s\n" "$NAME" "$MODE" "$OWNER"
  base64 < "$f" 2>/dev/null
  echo "__FILE_END__"
done
'"#,
        user_expr = user_expr
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", false, SSH_TIMEOUT_FAST)
            .await?;
    if res.stdout.contains("__NO_READ__=1") {
        return Err(format!(
            "当前 SSH 账号无权读取目标用户 {} 的 .ssh 目录（请使用 root 登录或切换到本人账号）",
            if target_user.is_empty() {
                srv.username.as_str()
            } else {
                target_user.as_str()
            }
        ));
    }
    let local_keys = state.db.list_ssh_keys().unwrap_or_default();
    parse_remote_keypairs_raw(server_id, &res.stdout, &local_keys)
}

pub async fn generate_remote_keypair(
    state: &AppState,
    input: RemoteKeyGenerateInput,
) -> Result<RemoteKeyPairItem, String> {
    let target_user = validate_linux_username(&input.username)?;
    let filename = validate_remote_key_filename(&input.filename)?;

    let gen_input = SshKeyGenerateInput {
        name: filename.clone(),
        group_name: String::new(),
        remark: String::new(),
        algorithm: input.algorithm.clone(),
        comment: input.comment.clone(),
        passphrase: input.passphrase.clone(),
        remember_passphrase: false,
        save_to_local_ssh: false,
        local_filename: String::new(),
    };
    let bundle = tokio::task::spawn_blocking(move || generate_keypair_sync(&gen_input))
        .await
        .map_err(|e| format!("生成远端密钥线程异常: {}", e))??;

    let priv_b64 = B64.encode(bundle.private_pem.as_bytes());
    let pub_b64 = B64.encode(format!("{}\n", bundle.public_key.trim()).as_bytes());
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let ts = Utc::now().timestamp();
    let script = format!(
        r#"sh -c '
set -e
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
if [ "$TARGET" != "$LOGIN" ] && [ "$(id -u)" != "0" ]; then
  echo "非 root 账号无权在用户 $TARGET 下生成密钥" >&2
  exit 13
fi
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
PRIV="$SSH_DIR/"{fname}
PUB="$PRIV.pub"
if [ -e "$PRIV" ] || [ -e "$PUB" ]; then
  echo "目标密钥文件已存在，已取消生成以防覆盖" >&2
  exit 17
fi
mkdir -p "$SSH_DIR"
chmod 700 "$SSH_DIR"
TMP_PRIV="$SSH_DIR/.key.tmp.{ts}.$$"
TMP_PUB="$TMP_PRIV.pub"
printf "%s" {priv_b64} | base64 -d > "$TMP_PRIV"
printf "%s" {pub_b64} | base64 -d > "$TMP_PUB"
chmod 600 "$TMP_PRIV"
chmod 644 "$TMP_PUB"
if [ "$(id -u)" = "0" ]; then
  GRP=$(id -gn "$TARGET" 2>/dev/null || echo "$TARGET")
  chown "$TARGET:$GRP" "$SSH_DIR" "$TMP_PRIV" "$TMP_PUB"
fi
mv -f "$TMP_PRIV" "$PRIV"
mv -f "$TMP_PUB" "$PUB"
echo "__OK__=$TARGET|$SSH_DIR"
'"#,
        user_expr = user_expr,
        fname = shell_quote_posix(&filename),
        ts = ts,
        priv_b64 = shell_quote_posix(&priv_b64),
        pub_b64 = shell_quote_posix(&pub_b64)
    );
    // 禁止 write_audit=true，防止 Base64 私钥写入审计日志
    let res =
        run_ssh_ops_with_timeout(state, input.server_id, &script, "ssh_key", false, SSH_TIMEOUT_FAST)
            .await?;
    let ok_line = res
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix("__OK__="))
        .unwrap_or("");
    if res.exit_code != 0 || ok_line.is_empty() {
        let detail = if !res.stderr.trim().is_empty() {
            res.stderr.trim()
        } else {
            res.stdout.trim()
        };
        record_sanitized_audit(
            state,
            input.server_id,
            format!("generate remote keypair {}", filename),
            res.exit_code,
            detail.to_string(),
        );
        return Err(format!("在远端生成 SSH 密钥失败: {}", detail));
    }

    let (resolved_user, ssh_dir) = ok_line.split_once('|').unwrap_or((target_user.as_str(), "~/.ssh"));
    record_sanitized_audit(
        state,
        input.server_id,
        format!(
            "generate remote keypair {}/{} ({}, {})",
            ssh_dir, filename, bundle.algorithm, bundle.fingerprint
        ),
        0,
        "OK".to_string(),
    );

    let local_match = state
        .db
        .list_ssh_keys()
        .unwrap_or_default()
        .into_iter()
        .find(|k| !k.fingerprint.is_empty() && k.fingerprint == bundle.fingerprint);

    Ok(RemoteKeyPairItem {
        name: filename.clone(),
        private_path: format!("{}/{}", ssh_dir, filename),
        public_path: format!("{}/{}.pub", ssh_dir, filename),
        has_private: true,
        has_public: true,
        private_mode: "600".to_string(),
        public_mode: "644".to_string(),
        owner: resolved_user.to_string(),
        algorithm: bundle.algorithm,
        key_bits: bundle.key_bits,
        fingerprint: bundle.fingerprint,
        comment: bundle.comment,
        public_key: bundle.public_key,
        is_encrypted: bundle.has_passphrase,
        perms_ok: true,
        perms_warning: String::new(),
        matched_local_key_id: local_match.as_ref().map(|k| k.id),
        matched_local_key_name: local_match.map(|k| k.name).unwrap_or_default(),
        parse_error: String::new(),
    })
}

pub async fn import_remote_keypair_to_vault(
    state: &AppState,
    input: ImportRemoteKeyInput,
) -> Result<SshKeyItem, String> {
    if input.name.trim().is_empty() {
        return Err("本地密钥名称不能为空".to_string());
    }
    let target_user = validate_linux_username(&input.username)?;
    let filename = validate_remote_key_filename(&input.filename)?;
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let script = format!(
        r#"sh -c '
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
PRIV="$HOME_DIR/.ssh/"{fname}
if [ ! -f "$PRIV" ] || [ ! -r "$PRIV" ]; then echo "私钥文件不存在或无读取权限: $PRIV" >&2; exit 4; fi
echo "__PRIV_BEGIN__"
base64 < "$PRIV" 2>/dev/null
echo "__PRIV_END__"
'"#,
        user_expr = user_expr,
        fname = shell_quote_posix(&filename)
    );
    let res =
        run_ssh_ops_with_timeout(state, input.server_id, &script, "ssh_key", false, SSH_TIMEOUT_FAST)
            .await?;
    if res.exit_code != 0 {
        return Err(format!("读取远端私钥失败: {}", res.stderr.trim()));
    }

    let mut b64 = String::new();
    let mut in_body = false;
    for line in res.stdout.lines() {
        if in_body {
            if line == "__PRIV_END__" {
                break;
            }
            b64.push_str(line.trim());
        } else if line == "__PRIV_BEGIN__" {
            in_body = true;
        }
    }
    if b64.is_empty() {
        return Err("远端私钥内容为空".to_string());
    }
    let raw = B64
        .decode(&b64)
        .map_err(|e| format!("解码远端私钥失败: {}", e))?;
    let pem = String::from_utf8(raw).map_err(|_| "远端私钥编码非 UTF-8".to_string())?;

    let meta = parse_private_key_material(&pem, input.passphrase.as_deref())?;
    let enc = encrypt_vault_pem(&state.secrets, &pem)?;
    let srv_name = state
        .db
        .get_server(input.server_id)
        .ok()
        .flatten()
        .map(|s| s.name)
        .unwrap_or_else(|| format!("#{}", input.server_id));
    let remark = if input.remark.trim().is_empty() {
        format!("从服务器「{}」~/.ssh/{} 拉取入库", srv_name, filename)
    } else {
        input.remark.trim().to_string()
    };

    let id = state.db.insert_ssh_key(&SshKeyRecord {
        id: 0,
        name: input.name.trim().to_string(),
        group_name: if input.group_name.trim().is_empty() {
            "服务器拉取".to_string()
        } else {
            input.group_name.trim().to_string()
        },
        remark,
        storage_mode: "vault".to_string(),
        algorithm: meta.algorithm,
        key_bits: meta.key_bits,
        fingerprint: meta.fingerprint.clone(),
        public_key: meta.public_key,
        comment: meta.comment,
        file_path: String::new(),
        private_key_enc: enc,
        has_passphrase: meta.is_encrypted,
        created_at: 0,
        updated_at: 0,
    })?;

    if meta.is_encrypted && meta.passphrase_verified {
        if let Some(ref pass) = input.passphrase {
            if !pass.is_empty() && input.remember_passphrase {
                state
                    .secrets
                    .save_secret(&SecretStore::ssh_key_passphrase(id), pass, true)?;
            }
        }
    }

    record_sanitized_audit(
        state,
        input.server_id,
        format!("import remote keypair {} ({}) -> local vault", filename, meta.fingerprint),
        0,
        "OK".to_string(),
    );

    let rec = state
        .db
        .get_ssh_key(id)?
        .ok_or_else(|| "拉取入库后读取密钥失败".to_string())?;
    Ok(to_item(state, rec, &build_bound_server_map(&state.db)))
}

pub async fn fix_remote_keypair_perm(
    state: &AppState,
    server_id: i64,
    username: &str,
    filename: &str,
) -> Result<String, String> {
    let target_user = validate_linux_username(username)?;
    let clean_name = validate_remote_key_filename(filename)?;
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let script = format!(
        r#"sh -c '
set -e
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
if [ "$TARGET" != "$LOGIN" ] && [ "$(id -u)" != "0" ]; then
  echo "非 root 账号无权修复用户 $TARGET 的密钥权限" >&2
  exit 13
fi
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
PRIV="$SSH_DIR/"{fname}
PUB="$PRIV.pub"
chmod 700 "$SSH_DIR"
if [ -f "$PRIV" ]; then chmod 600 "$PRIV"; fi
if [ -f "$PUB" ]; then chmod 644 "$PUB"; fi
if [ "$(id -u)" = "0" ]; then
  GRP=$(id -gn "$TARGET" 2>/dev/null || echo "$TARGET")
  chown "$TARGET:$GRP" "$SSH_DIR"
  if [ -f "$PRIV" ]; then chown "$TARGET:$GRP" "$PRIV"; fi
  if [ -f "$PUB" ]; then chown "$TARGET:$GRP" "$PUB"; fi
fi
echo "OK"
'"#,
        user_expr = user_expr,
        fname = shell_quote_posix(&clean_name)
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", true, SSH_TIMEOUT_FAST)
            .await?;
    if res.exit_code != 0 {
        return Err(format!("修复远端密钥权限失败: {}", res.stderr.trim()));
    }
    Ok(format!("已修复 {} 权限（私钥 600 / 公钥 644）", clean_name))
}

pub async fn delete_remote_keypair(
    state: &AppState,
    server_id: i64,
    username: &str,
    filename: &str,
    delete_public: bool,
) -> Result<String, String> {
    let target_user = validate_linux_username(username)?;
    let clean_name = validate_remote_key_filename(filename)?;
    let user_expr = if target_user.is_empty() {
        "$(id -un 2>/dev/null || whoami)".to_string()
    } else {
        shell_quote_posix(&target_user)
    };
    let pub_rm = if delete_public {
        "if [ -f \"$PUB\" ]; then rm -f \"$PUB\"; fi"
    } else {
        ""
    };
    let script = format!(
        r#"sh -c '
set -e
LOGIN=$(id -un 2>/dev/null || whoami)
TARGET={user_expr}
if [ "$TARGET" != "$LOGIN" ] && [ "$(id -u)" != "0" ]; then
  echo "非 root 账号无权删除用户 $TARGET 的密钥文件" >&2
  exit 13
fi
HOME_DIR=$(getent passwd "$TARGET" 2>/dev/null | cut -d: -f6)
if [ -z "$HOME_DIR" ] && [ "$TARGET" = "$LOGIN" ]; then HOME_DIR="$HOME"; fi
if [ -z "$HOME_DIR" ]; then echo "无法定位用户 $TARGET 的家目录" >&2; exit 2; fi
SSH_DIR="$HOME_DIR/.ssh"
PRIV="$SSH_DIR/"{fname}
PUB="$PRIV.pub"
if [ -f "$PRIV" ]; then rm -f "$PRIV"; fi
{pub_rm}
echo "OK"
'"#,
        user_expr = user_expr,
        fname = shell_quote_posix(&clean_name),
        pub_rm = pub_rm
    );
    let res =
        run_ssh_ops_with_timeout(state, server_id, &script, "ssh_key", true, SSH_TIMEOUT_FAST)
            .await?;
    if res.exit_code != 0 {
        return Err(format!("删除远端密钥失败: {}", res.stderr.trim()));
    }
    Ok(if delete_public {
        format!("已删除远端密钥 {} 及 {}.pub", clean_name, clean_name)
    } else {
        format!("已删除远端私钥 {}", clean_name)
    })
}

pub async fn import_legacy_server_keys(
    state: &AppState,
) -> Result<ImportLegacyServerKeysResult, String> {
    let servers = state.db.list_servers()?;
    let mut existing = state.db.list_ssh_keys()?;
    let mut imported_count = 0usize;
    let mut bound_count = 0usize;
    let mut skipped_count = 0usize;
    let mut messages = Vec::new();

    for srv in servers {
        if srv.auth_type != "key" || srv.ssh_key_id.is_some() || srv.key_path.trim().is_empty() {
            continue;
        }
        let path_str = srv.key_path.trim().to_string();
        let pem_text = match std::fs::read_to_string(&path_str) {
            Ok(s) => s,
            Err(e) => {
                skipped_count += 1;
                messages.push(format!("「{}」跳过：读取本机文件失败 ({})", srv.name, e));
                continue;
            }
        };
        let saved_pass = state.secrets.get_secret(&SecretStore::server_key(srv.id));
        let meta = match parse_private_key_material(&pem_text, saved_pass.as_deref()) {
            Ok(m) => m,
            Err(e) => {
                skipped_count += 1;
                messages.push(format!("「{}」跳过：解析私钥失败 ({})", srv.name, e));
                continue;
            }
        };

        let matched_id = existing
            .iter()
            .find(|k| {
                (!meta.fingerprint.is_empty() && k.fingerprint == meta.fingerprint)
                    || k.file_path.trim() == path_str
            })
            .map(|k| k.id);

        let kid = if let Some(eid) = matched_id {
            if meta.is_encrypted && meta.passphrase_verified {
                if let Some(ref p) = saved_pass {
                    if !p.is_empty()
                        && !state.secrets.has_secret(&SecretStore::ssh_key_passphrase(eid))
                    {
                        let _ = state.secrets.save_secret(
                            &SecretStore::ssh_key_passphrase(eid),
                            p,
                            srv.remember_secret,
                        );
                    }
                }
            }
            eid
        } else {
            let fname = Path::new(&path_str)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "id_key".to_string());
            let new_rec = SshKeyRecord {
                id: 0,
                name: format!("{} ({})", srv.name, fname),
                group_name: if srv.group_name.trim().is_empty() {
                    "旧配置纳管".to_string()
                } else {
                    srv.group_name.clone()
                },
                remark: format!("由服务器「{}」原有私钥路径自动纳管", srv.name),
                storage_mode: "file".to_string(),
                algorithm: meta.algorithm,
                key_bits: meta.key_bits,
                fingerprint: meta.fingerprint,
                public_key: meta.public_key,
                comment: meta.comment,
                file_path: path_str,
                private_key_enc: String::new(),
                has_passphrase: meta.is_encrypted,
                created_at: 0,
                updated_at: 0,
            };
            let new_id = state.db.insert_ssh_key(&new_rec)?;
            if meta.is_encrypted && meta.passphrase_verified {
                if let Some(ref p) = saved_pass {
                    if !p.is_empty() {
                        let _ = state.secrets.save_secret(
                            &SecretStore::ssh_key_passphrase(new_id),
                            p,
                            srv.remember_secret,
                        );
                    }
                }
            }
            if let Ok(Some(saved_rec)) = state.db.get_ssh_key(new_id) {
                existing.push(saved_rec);
            }
            imported_count += 1;
            new_id
        };

        state.db.update_server_ssh_key_auth(srv.id, kid)?;
        state.ssh_pool.invalidate(srv.id).await;
        bound_count += 1;
        messages.push(format!("「{}」已关联密钥库记录 #{}", srv.name, kid));
    }

    Ok(ImportLegacyServerKeysResult {
        imported_count,
        bound_count,
        skipped_count,
        messages,
    })
}

// ───────────────────────── 单元测试 ─────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vault_encrypt_decrypt_roundtrip() {
        let secrets = SecretStore::new_memory_only();
        let sample = "-----BEGIN OPENSSH PRIVATE KEY-----\nhello-world\n-----END OPENSSH PRIVATE KEY-----\n";
        let enc = encrypt_vault_pem(&secrets, sample).expect("encrypt");
        assert!(enc.starts_with("v1:"));
        assert!(!enc.contains("hello-world"));
        let dec = decrypt_vault_pem(&secrets, &enc).expect("decrypt");
        assert_eq!(dec, sample);

        // 篡改密文应报错
        let mut bad = enc.clone();
        bad.push('A');
        assert!(decrypt_vault_pem(&secrets, &bad).is_err());
    }

    #[test]
    fn test_generate_ed25519_and_ecdsa_with_passphrase() {
        let ed = generate_keypair_sync(&SshKeyGenerateInput {
            name: "test-ed".to_string(),
            group_name: "测试".to_string(),
            remark: String::new(),
            algorithm: "ed25519".to_string(),
            comment: "alex@win".to_string(),
            passphrase: Some("s3cr3t!".to_string()),
            remember_passphrase: false,
            save_to_local_ssh: false,
            local_filename: String::new(),
        })
        .expect("generate ed25519");
        assert_eq!(ed.algorithm, "ed25519");
        assert_eq!(ed.key_bits, 256);
        assert!(ed.fingerprint.starts_with("SHA256:"));
        assert!(ed.has_passphrase);
        assert!(ed.public_key.starts_with("ssh-ed25519 "));

        // 无口令仍可识别 encrypted 并提取相同指纹
        let meta_no_pass = parse_private_key_material(&ed.private_pem, None).expect("meta");
        assert!(meta_no_pass.is_encrypted);
        assert!(!meta_no_pass.passphrase_verified);
        assert_eq!(meta_no_pass.fingerprint, ed.fingerprint);

        // 错误口令报错
        assert!(parse_private_key_material(&ed.private_pem, Some("wrong")).is_err());

        // 正确口令验证通过
        let meta_ok = parse_private_key_material(&ed.private_pem, Some("s3cr3t!")).expect("ok");
        assert!(meta_ok.passphrase_verified);
        assert_eq!(meta_ok.fingerprint, ed.fingerprint);

        // ECDSA P-256
        let ec = generate_keypair_sync(&SshKeyGenerateInput {
            name: "test-ec".to_string(),
            group_name: "测试".to_string(),
            remark: String::new(),
            algorithm: "ecdsa-p256".to_string(),
            comment: String::new(),
            passphrase: None,
            remember_passphrase: false,
            save_to_local_ssh: false,
            local_filename: String::new(),
        })
        .expect("generate ecdsa");
        assert_eq!(ec.algorithm, "ecdsa-p256");
        assert_eq!(ec.key_bits, 256);
        assert!(ec.fingerprint.starts_with("SHA256:"));
    }

    #[test]
    fn test_parse_authorized_keys_with_options_and_dedup() {
        let ed = generate_keypair_sync(&SshKeyGenerateInput {
            name: "k1".to_string(),
            group_name: String::new(),
            remark: String::new(),
            algorithm: "ed25519".to_string(),
            comment: "deploy@ops".to_string(),
            passphrase: None,
            remember_passphrase: false,
            save_to_local_ssh: false,
            local_filename: String::new(),
        })
        .unwrap();
        let content = format!(
            "# 顶部注释\n\nfrom=\"10.0.0.1,10.0.0.2\",no-port-forwarding {}\nnot-a-valid-key-line\n",
            ed.public_key
        );
        let local_keys = vec![SshKeyRecord {
            id: 7,
            name: "主站密钥".to_string(),
            group_name: "生产".to_string(),
            remark: String::new(),
            storage_mode: "vault".to_string(),
            algorithm: "ed25519".to_string(),
            key_bits: 256,
            fingerprint: ed.fingerprint.clone(),
            public_key: ed.public_key.clone(),
            comment: "deploy@ops".to_string(),
            file_path: String::new(),
            private_key_enc: String::new(),
            has_passphrase: false,
            created_at: 0,
            updated_at: 0,
        }];
        let items = parse_authorized_keys_content(&content, &local_keys, Some(&ed.fingerprint));
        assert_eq!(items.len(), 2);
        assert!(items[0].valid);
        assert_eq!(items[0].line_no, 3);
        assert_eq!(items[0].options, "from=\"10.0.0.1,10.0.0.2\",no-port-forwarding");
        assert_eq!(items[0].matched_local_key_id, Some(7));
        assert_eq!(items[0].matched_local_key_name, "主站密钥");
        assert!(items[0].is_current_server_key);
        assert!(!items[1].valid);
        assert_eq!(items[1].line_no, 4);
    }

    #[test]
    fn test_parse_sshd_t_and_findings() {
        let out = "port 2222\npubkeyauthentication yes\npasswordauthentication yes\npermitrootlogin yes\n";
        let m = parse_sshd_effective_map(out);
        assert_eq!(m.get("port").map(String::as_str), Some("2222"));
        assert_eq!(m.get("passwordauthentication").map(String::as_str), Some("yes"));
        let f = build_sshd_findings("yes", "yes", "yes", 2, true);
        assert!(f.iter().any(|x| x.level == "ok" && x.title.contains("公钥")));
        assert!(f.iter().any(|x| x.level == "warn" && x.title.contains("密码")));
        assert!(f.iter().any(|x| x.level == "warn" && x.title.contains("PermitRootLogin")));
    }

    #[test]
    fn test_parse_remote_keypairs_paired_and_orphan() {
        let ed = generate_keypair_sync(&SshKeyGenerateInput {
            name: "srv-ed".to_string(),
            group_name: String::new(),
            remark: String::new(),
            algorithm: "ed25519".to_string(),
            comment: "root@vps".to_string(),
            passphrase: Some("pw123".to_string()),
            remember_passphrase: false,
            save_to_local_ssh: false,
            local_filename: String::new(),
        })
        .unwrap();
        let orphan = generate_keypair_sync(&SshKeyGenerateInput {
            name: "git-deploy".to_string(),
            group_name: String::new(),
            remark: String::new(),
            algorithm: "ed25519".to_string(),
            comment: "git@ci".to_string(),
            passphrase: None,
            remember_passphrase: false,
            save_to_local_ssh: false,
            local_filename: String::new(),
        })
        .unwrap();

        let stdout = format!(
            "__LOGIN__=root\n__USER__=root\n__HOME__=/root\n__SSH_MODE__=700\n__SSH_OWNER__=root\n\
             __FILE_BEGIN__\tid_ed25519\t644\troot\n{}\n__FILE_END__\n\
             __FILE_BEGIN__\tid_ed25519.pub\t644\troot\n{}\n__FILE_END__\n\
             __FILE_BEGIN__\tdeploy_ci\t600\troot\n{}\n__FILE_END__\n",
            B64.encode(ed.private_pem.as_bytes()),
            B64.encode(ed.public_key.as_bytes()),
            B64.encode(orphan.private_pem.as_bytes()),
        );
        let local_keys = vec![SshKeyRecord {
            id: 9,
            name: "本地同款密钥".to_string(),
            group_name: "默认".to_string(),
            remark: String::new(),
            storage_mode: "vault".to_string(),
            algorithm: "ed25519".to_string(),
            key_bits: 256,
            fingerprint: orphan.fingerprint.clone(),
            public_key: orphan.public_key.clone(),
            comment: "git@ci".to_string(),
            file_path: String::new(),
            private_key_enc: String::new(),
            has_passphrase: false,
            created_at: 0,
            updated_at: 0,
        }];
        let res = parse_remote_keypairs_raw(1, &stdout, &local_keys).expect("parse remote pairs");
        assert_eq!(res.items.len(), 2);

        // id_ed25519 排第一：成对 + 加密 + 权限 644 告警
        let first = &res.items[0];
        assert_eq!(first.name, "id_ed25519");
        assert!(first.has_private && first.has_public);
        assert!(first.is_encrypted);
        assert!(!first.perms_ok);
        assert!(first.perms_warning.contains("644"));
        assert_eq!(first.fingerprint, ed.fingerprint);

        // deploy_ci 排第二：仅私钥自动推导公钥 + 匹配本地库
        let second = &res.items[1];
        assert_eq!(second.name, "deploy_ci");
        assert!(second.has_private && !second.has_public);
        assert!(second.perms_ok);
        assert_eq!(second.fingerprint, orphan.fingerprint);
        assert_eq!(second.matched_local_key_id, Some(9));
        assert_eq!(second.matched_local_key_name, "本地同款密钥");

        // 文件名安全校验
        assert!(validate_remote_key_filename("id_ed25519").is_ok());
        assert!(validate_remote_key_filename("authorized_keys").is_err());
        assert!(validate_remote_key_filename("id_rsa.pub").is_err());
        assert!(validate_remote_key_filename("../evil").is_err());
    }
}

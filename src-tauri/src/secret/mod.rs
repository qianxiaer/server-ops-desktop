use std::collections::HashMap;
use std::sync::RwLock;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rand_core::{OsRng, RngCore};

const SERVICE_NAME: &str = "com.personal.serverops";

/// 凭据安全存储：勾选记住时写入 Windows 凭据管理器，否则仅保留在进程内存中。
pub struct SecretStore {
    memory: RwLock<HashMap<String, String>>,
    #[cfg(test)]
    memory_only: bool,
}

impl SecretStore {
    pub fn new() -> Self {
        Self {
            memory: RwLock::new(HashMap::new()),
            #[cfg(test)]
            memory_only: false,
        }
    }

    #[cfg(test)]
    pub fn new_memory_only() -> Self {
        Self {
            memory: RwLock::new(HashMap::new()),
            memory_only: true,
        }
    }

    pub fn server_key(server_id: i64) -> String {
        format!("server:{}:secret", server_id)
    }

    pub fn bt_api_key(server_id: i64) -> String {
        format!("server:{}:bt_api_key", server_id)
    }

    pub fn gitea_token(server_id: i64) -> String {
        format!("server:{}:gitea_token", server_id)
    }

    pub fn gitea_account_token(server_id: i64, account_id: i64) -> String {
        format!("server:{}:gitea_account:{}:token", server_id, account_id)
    }

    pub fn rmq_password(server_id: i64) -> String {
        format!("server:{}:rmq_password", server_id)
    }

    pub fn channel_key(channel_id: i64) -> String {
        format!("channel:{}:secret", channel_id)
    }

    pub fn ssh_vault_master_key() -> String {
        "vault:ssh_keys:master".to_string()
    }

    pub fn ssh_key_passphrase(key_id: i64) -> String {
        format!("ssh_key:{}:passphrase", key_id)
    }

    /// 获取或生成用于 AES-256-GCM 托管加密私钥的 32 字节主密钥（Base64 后仅 44 字符，避开 Windows 凭据管理器长度限制）。
    pub fn get_or_create_vault_master_key(&self) -> Result<[u8; 32], String> {
        let key_name = Self::ssh_vault_master_key();
        if let Some(existing_b64) = self.get_secret(&key_name) {
            let decoded = B64
                .decode(existing_b64.trim())
                .map_err(|e| format!("解码密钥库主密钥失败: {}", e))?;
            if decoded.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&decoded);
                return Ok(arr);
            }
            return Err("密钥库主密钥长度异常，已拒绝解密以防数据损坏".to_string());
        }
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        let b64 = B64.encode(raw);
        self.save_secret(&key_name, &b64, true)?;
        Ok(raw)
    }

    pub fn save_secret(&self, key: &str, value: &str, remember: bool) -> Result<(), String> {
        if let Ok(mut guard) = self.memory.write() {
            guard.insert(key.to_string(), value.to_string());
        }
        #[cfg(test)]
        if self.memory_only {
            return Ok(());
        }
        if remember {
            let entry = keyring::Entry::new(SERVICE_NAME, key)
                .map_err(|e| format!("初始化系统凭据条目失败: {}", e))?;
            entry
                .set_password(value)
                .map_err(|e| format!("写入系统凭据管理器失败: {}", e))?;
        } else {
            let _ = self.delete_keyring_only(key);
        }
        Ok(())
    }

    pub fn get_secret(&self, key: &str) -> Option<String> {
        if let Ok(guard) = self.memory.read() {
            if let Some(val) = guard.get(key) {
                if !val.is_empty() {
                    return Some(val.clone());
                }
            }
        }
        #[cfg(test)]
        if self.memory_only {
            return None;
        }
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, key) {
            if let Ok(val) = entry.get_password() {
                if !val.is_empty() {
                    if let Ok(mut guard) = self.memory.write() {
                        guard.insert(key.to_string(), val.clone());
                    }
                    return Some(val);
                }
            }
        }
        None
    }

    pub fn has_secret(&self, key: &str) -> bool {
        self.get_secret(key).is_some()
    }

    pub fn delete_secret(&self, key: &str) {
        if let Ok(mut guard) = self.memory.write() {
            guard.remove(key);
        }
        #[cfg(test)]
        if self.memory_only {
            return;
        }
        let _ = self.delete_keyring_only(key);
    }

    fn delete_keyring_only(&self, key: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE_NAME, key)
            .map_err(|e| format!("删除凭据条目失败: {}", e))?;
        let _ = entry.delete_credential();
        Ok(())
    }
}

use std::path::PathBuf;

use crate::models::SshConfigCandidate;

pub fn load_local_ssh_config() -> Result<Vec<SshConfigCandidate>, String> {
    let Some(home) = dirs::home_dir() else {
        return Ok(Vec::new());
    };
    let path = home.join(".ssh").join("config");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("读取 {} 失败: {}", path.display(), e))?;
    Ok(parse_ssh_config_text(&content, &home))
}

pub fn parse_ssh_config_text(text: &str, home_dir: &PathBuf) -> Vec<SshConfigCandidate> {
    let mut results = Vec::new();
    let mut current: Option<SshConfigCandidate> = None;

    let flush = |item: Option<SshConfigCandidate>, out: &mut Vec<SshConfigCandidate>| {
        if let Some(c) = item {
            if !c.host.is_empty() && !c.alias.contains('*') && !c.alias.contains('?') {
                out.push(c);
            }
        }
    };

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c.is_whitespace() || c == '=');
        let key = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let val = parts.next().unwrap_or("").trim().trim_matches('"');
        if val.is_empty() {
            continue;
        }

        if key == "host" {
            flush(current.take(), &mut results);
            let first_alias = val.split_whitespace().next().unwrap_or("").to_string();
            current = Some(SshConfigCandidate {
                alias: first_alias.clone(),
                host: if first_alias.contains('*') {
                    String::new()
                } else {
                    first_alias
                },
                port: 22,
                username: "root".to_string(),
                key_path: String::new(),
                auth_type: "password".to_string(),
            });
            continue;
        }

        if let Some(ref mut c) = current {
            match key.as_str() {
                "hostname" => c.host = val.to_string(),
                "port" => {
                    if let Ok(p) = val.parse::<u16>() {
                        c.port = p;
                    }
                }
                "user" => c.username = val.to_string(),
                "identityfile" => {
                    let expanded = if val.starts_with("~/") || val.starts_with("~\\") {
                        home_dir.join(&val[2..]).to_string_lossy().to_string()
                    } else {
                        val.to_string()
                    };
                    c.key_path = expanded;
                    c.auth_type = "key".to_string();
                }
                _ => {}
            }
        }
    }

    flush(current, &mut results);
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ssh_config() {
        let txt = r#"
Host *
    ServerAliveInterval 60

Host hk-vps
    HostName 47.100.1.2
    Port 2222
    User ubuntu
    IdentityFile ~/.ssh/id_ed25519
"#;
        let home = PathBuf::from("C:\\Users\\Demo");
        let list = parse_ssh_config_text(txt, &home);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].alias, "hk-vps");
        assert_eq!(list[0].host, "47.100.1.2");
        assert_eq!(list[0].port, 2222);
        assert_eq!(list[0].username, "ubuntu");
        assert_eq!(list[0].auth_type, "key");
        assert!(list[0].key_path.contains("id_ed25519"));
    }
}

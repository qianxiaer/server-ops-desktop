/// 宝塔安全护栏：禁止本工具修改系统防火墙、宝塔核心目录或高危破坏性指令。
pub fn validate_safe_command(cmd: &str) -> Result<(), String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("命令不能为空".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let blocked_patterns = [
        ("iptables", "安全策略由宝塔接管，禁止通过本工具修改 iptables 防火墙"),
        ("ip6tables", "安全策略由宝塔接管，禁止修改 ip6tables"),
        ("ufw ", "安全策略由宝塔接管，禁止修改 UFW 防火墙"),
        ("firewall-cmd", "安全策略由宝塔接管，禁止修改 firewalld 防火墙"),
        ("fail2ban", "安全策略由宝塔接管，禁止修改 Fail2Ban"),
        ("/www/server/panel", "禁止直接修改宝塔面板核心目录 /www/server/panel"),
        ("rm -rf /", "拦截高危根目录删除指令"),
        ("rm -rf /*", "拦截高危根目录删除指令"),
        ("mkfs", "拦截磁盘格式化指令"),
        ("dd if=", "拦截底层块设备写入指令"),
        (":(){:|:&};:", "拦截 Fork 炸弹"),
    ];
    for (pat, reason) in blocked_patterns {
        if lower.contains(pat) {
            return Err(reason.to_string());
        }
    }
    Ok(())
}

pub fn validate_identifier(name: &str, kind: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 128 {
        return Err(format!("无效的{}名称长度", kind));
    }
    let ok = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '@'));
    if !ok {
        return Err(format!("{}名称包含非法字符: {}", kind, name));
    }
    Ok(())
}

pub fn parse_systemd_list(raw: &str) -> Vec<crate::models::SystemdService> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let unit = cols[0].to_string();
        if !unit.ends_with(".service") {
            continue;
        }
        out.push(crate::models::SystemdService {
            unit,
            load: cols[1].to_string(),
            active: cols[2].to_string(),
            sub: cols[3].to_string(),
            description: if cols.len() > 4 {
                cols[4..].join(" ")
            } else {
                String::new()
            },
        });
    }
    out
}

pub fn parse_docker_ps(raw: &str) -> Vec<crate::models::DockerContainer> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        out.push(crate::models::DockerContainer {
            id: cols[0].to_string(),
            name: cols[1].to_string(),
            image: cols[2].to_string(),
            state: cols[3].to_string(),
            status: cols[4].to_string(),
            ports: cols.get(5).copied().unwrap_or("").to_string(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_baota_safety_guard() {
        assert!(validate_safe_command("ufw allow 8080").is_err());
        assert!(validate_safe_command("iptables -F").is_err());
        assert!(validate_safe_command("cat /www/server/panel/data/port.pl").is_err());
        assert!(validate_safe_command("rm -rf /").is_err());
        assert!(validate_safe_command("systemctl restart nginx").is_ok());
        assert!(validate_safe_command("ps aux --sort=-%mem | head -n 11").is_ok());
    }

    #[test]
    fn test_identifier_validation() {
        assert!(validate_identifier("nginx.service", "服务").is_ok());
        assert!(validate_identifier("my_app-01", "容器").is_ok());
        assert!(validate_identifier("nginx; rm -rf /", "服务").is_err());
    }
}

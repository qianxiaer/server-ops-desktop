use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use hmac::{Hmac, Mac};
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use sha2::Sha256;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

use crate::models::AlertChannel;
use crate::secret::SecretStore;

type HmacSha256 = Hmac<Sha256>;

pub async fn send_notification(
    app: &AppHandle,
    channel: &AlertChannel,
    secrets: &SecretStore,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let secret = secrets
        .get_secret(&SecretStore::channel_key(channel.id))
        .unwrap_or_default();

    match channel.channel_type.as_str() {
        "desktop" => {
            app.notification()
                .builder()
                .title(title)
                .body(body)
                .show()
                .map_err(|e| format!("桌面通知失败: {}", e))?;
            Ok(())
        }
        "feishu" => send_feishu(&channel.config, &secret, title, body).await,
        "wecom" => send_wecom(&channel.config, title, body).await,
        "serverchan" => send_serverchan(&channel.config, &secret, title, body).await,
        "webhook" => send_generic_webhook(&channel.config, &secret, title, body).await,
        "smtp" => send_smtp(&channel.config, &secret, title, body).await,
        other => Err(format!("不支持的告警渠道类型: {}", other)),
    }
}

async fn send_feishu(
    cfg: &serde_json::Value,
    secret: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let url = cfg
        .get("webhookUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if url.is_empty() {
        return Err("飞书 Webhook URL 不能为空".to_string());
    }

    let mut payload = serde_json::json!({
        "msg_type": "text",
        "content": {
            "text": format!("[{}]\n{}", title, body)
        }
    });

    if !secret.is_empty() {
        let ts = Utc::now().timestamp();
        let string_to_sign = format!("{}\n{}", ts, secret);
        let mut mac = HmacSha256::new_from_slice(string_to_sign.as_bytes())
            .map_err(|e| format!("飞书签名初始化失败: {}", e))?;
        mac.update(&[]);
        let sign = BASE64.encode(mac.finalize().into_bytes());
        payload["timestamp"] = serde_json::json!(ts.to_string());
        payload["sign"] = serde_json::json!(sign);
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("飞书请求失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("飞书返回 HTTP {}", resp.status()));
    }
    Ok(())
}

async fn send_wecom(cfg: &serde_json::Value, title: &str, body: &str) -> Result<(), String> {
    let url = cfg
        .get("webhookUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if url.is_empty() {
        return Err("企业微信 Webhook URL 不能为空".to_string());
    }
    let payload = serde_json::json!({
        "msgtype": "markdown",
        "markdown": {
            "content": format!("**{}**\n{}", title, body)
        }
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("企业微信请求失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("企业微信返回 HTTP {}", resp.status()));
    }
    Ok(())
}

async fn send_serverchan(
    cfg: &serde_json::Value,
    secret: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let provider = cfg
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("serverchan");
    let sendkey = if !secret.is_empty() {
        secret.to_string()
    } else {
        cfg.get("sendKey")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    if sendkey.is_empty() {
        return Err("微信推送 SendKey / Token 不能为空".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    if provider == "pushplus" {
        let resp = client
            .post("https://www.pushplus.plus/send")
            .json(&serde_json::json!({
                "token": sendkey,
                "title": title,
                "content": body,
                "template": "txt"
            }))
            .send()
            .await
            .map_err(|e| format!("PushPlus 请求失败: {}", e))?;
        if !resp.status().is_success() {
            return Err(format!("PushPlus 返回 HTTP {}", resp.status()));
        }
    } else {
        let url = format!("https://sctapi.ftqq.com/{}.send", sendkey);
        let resp = client
            .post(url)
            .form(&[("title", title), ("desp", body)])
            .send()
            .await
            .map_err(|e| format!("Server酱请求失败: {}", e))?;
        if !resp.status().is_success() {
            return Err(format!("Server酱返回 HTTP {}", resp.status()));
        }
    }
    Ok(())
}

async fn send_generic_webhook(
    cfg: &serde_json::Value,
    secret: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let url = cfg
        .get("webhookUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if url.is_empty() {
        return Err("Webhook URL 不能为空".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.post(url).json(&serde_json::json!({
        "title": title,
        "message": body,
        "timestamp": Utc::now().timestamp()
    }));
    if !secret.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", secret));
    }
    let resp = req.send().await.map_err(|e| format!("Webhook 请求失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Webhook 返回 HTTP {}", resp.status()));
    }
    Ok(())
}

async fn send_smtp(
    cfg: &serde_json::Value,
    password: &str,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let host = cfg.get("host").and_then(|v| v.as_str()).unwrap_or("").trim();
    let port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(465) as u16;
    let username = cfg
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let from = cfg
        .get("from")
        .and_then(|v| v.as_str())
        .unwrap_or(username)
        .trim();
    let to = cfg.get("to").and_then(|v| v.as_str()).unwrap_or("").trim();

    if host.is_empty() || username.is_empty() || to.is_empty() {
        return Err("SMTP 主机、用户名与收件人不能为空".to_string());
    }

    let email = Message::builder()
        .from(from.parse().map_err(|e| format!("发件人格式错误: {}", e))?)
        .to(to.parse().map_err(|e| format!("收件人格式错误: {}", e))?)
        .subject(title)
        .header(ContentType::TEXT_PLAIN)
        .body(body.to_string())
        .map_err(|e| format!("构建邮件失败: {}", e))?;

    let creds = Credentials::new(username.to_string(), password.to_string());
    let mailer = if port == 465 {
        AsyncSmtpTransport::<Tokio1Executor>::relay(host)
            .map_err(|e| format!("SMTP Relay 初始化失败: {}", e))?
            .port(port)
            .credentials(creds)
            .build()
    } else {
        AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
            .map_err(|e| format!("SMTP STARTTLS 初始化失败: {}", e))?
            .port(port)
            .credentials(creds)
            .build()
    };

    mailer
        .send(email)
        .await
        .map_err(|e| format!("发送邮件失败: {}", e))?;
    Ok(())
}

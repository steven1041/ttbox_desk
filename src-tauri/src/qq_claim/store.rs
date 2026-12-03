// 每日自动领钻石：本地存储（JSON + AES-GCM 加密 cookie）
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tauri::Manager;

use super::model::*;

pub fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("获取数据目录失败: {e}"))?;
    let dir = base.join("qq_claim");
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    Ok(dir)
}

fn load_or_create_key(dir: &PathBuf) -> Result<[u8; 32], String> {
    let path = dir.join("secret.key");
    if let Ok(bytes) = fs::read(&path) {
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    fs::write(&path, key).map_err(|e| format!("写入密钥失败: {e}"))?;
    Ok(key)
}

fn encrypt_string(key: &[u8; 32], plain: &str) -> Result<String, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("初始化加密失败: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plain.as_bytes())
        .map_err(|e| format!("加密失败: {e}"))?;
    let mut data = nonce_bytes.to_vec();
    data.extend_from_slice(&ct);
    Ok(B64.encode(data))
}

fn decrypt_string(key: &[u8; 32], enc: &str) -> Result<String, String> {
    let data = B64
        .decode(enc)
        .map_err(|e| format!("base64 解码失败: {e}"))?;
    if data.len() < 12 {
        return Err("密文太短".to_string());
    }
    let (nonce, ct) = data.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("初始化解密失败: {e}"))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|e| format!("解密失败: {e}"))?;
    String::from_utf8(plain).map_err(|e| format!("UTF-8 解码失败: {e}"))
}

/// 磁盘上的账号结构：cookie 整体加密成一个字符串
#[derive(Serialize, Deserialize)]
struct StoredAccount {
    id: String,
    uin: String,
    nickname: String,
    enabled: bool,
    needs_relogin: bool,
    needs_binding: bool,
    params: HashMap<String, String>,
    added_at: String,
    cookies_updated_at: String,
    last_claim_date: Option<String>,
    last_claim_ok: bool,
    last_claim_msg: String,
    enc_cookies: String,
}

impl StoredAccount {
    fn from_account(a: &QQAccount, key: &[u8; 32]) -> Result<Self, String> {
        let enc_cookies = encrypt_string(
            key,
            &serde_json::to_string(&a.cookies).map_err(|e| e.to_string())?,
        )?;
        Ok(Self {
            id: a.id.clone(),
            uin: a.uin.clone(),
            nickname: a.nickname.clone(),
            enabled: a.enabled,
            needs_relogin: a.needs_relogin,
            needs_binding: a.needs_binding,
            params: a.params.clone(),
            added_at: a.added_at.clone(),
            cookies_updated_at: a.cookies_updated_at.clone(),
            last_claim_date: a.last_claim_date.clone(),
            last_claim_ok: a.last_claim_ok,
            last_claim_msg: a.last_claim_msg.clone(),
            enc_cookies,
        })
    }

    fn into_account(self, key: &[u8; 32]) -> QQAccount {
        let cookies: CookieMap = decrypt_string(key, &self.enc_cookies)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        QQAccount {
            id: self.id,
            uin: self.uin,
            nickname: self.nickname,
            cookies,
            enabled: self.enabled,
            needs_relogin: self.needs_relogin,
            needs_binding: self.needs_binding,
            params: self.params,
            added_at: self.added_at,
            cookies_updated_at: self.cookies_updated_at,
            last_claim_date: self.last_claim_date,
            last_claim_ok: self.last_claim_ok,
            last_claim_msg: self.last_claim_msg,
        }
    }
}

pub fn load_accounts(app: &tauri::AppHandle) -> Result<Vec<QQAccount>, String> {
    let dir = data_dir(app)?;
    let path = dir.join("accounts.json");
    if !path.exists() {
        return Ok(vec![]);
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("读取账号文件失败: {e}"))?;
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let stored: Vec<StoredAccount> =
        serde_json::from_str(&text).map_err(|e| format!("解析账号文件失败: {e}"))?;
    let key = load_or_create_key(&dir)?;
    Ok(stored.into_iter().map(|s| s.into_account(&key)).collect())
}

pub fn save_accounts(app: &tauri::AppHandle, accounts: &[QQAccount]) -> Result<(), String> {
    let dir = data_dir(app)?;
    let key = load_or_create_key(&dir)?;
    let mut stored = Vec::with_capacity(accounts.len());
    for a in accounts {
        stored.push(StoredAccount::from_account(a, &key)?);
    }
    let text = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?;
    fs::write(dir.join("accounts.json"), text).map_err(|e| format!("写入账号文件失败: {e}"))?;
    Ok(())
}

const MAX_RECORDS: usize = 500;

pub fn load_records(app: &tauri::AppHandle) -> Result<Vec<ClaimRecord>, String> {
    let dir = data_dir(app)?;
    let path = dir.join("records.json");
    if !path.exists() {
        return Ok(vec![]);
    }
    let text = fs::read_to_string(&path).unwrap_or_else(|_| "[]".to_string());
    let records: Vec<ClaimRecord> =
        serde_json::from_str(&text).map_err(|e| format!("解析记录失败: {e}"))?;
    Ok(records)
}

pub fn append_record(app: &tauri::AppHandle, record: ClaimRecord) -> Result<(), String> {
    let mut records = load_records(app)?;
    records.push(record);
    if records.len() > MAX_RECORDS {
        records = records.split_off(records.len() - MAX_RECORDS);
    }
    let dir = data_dir(app)?;
    let text = serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?;
    fs::write(dir.join("records.json"), text).map_err(|e| format!("写入记录失败: {e}"))?;
    Ok(())
}

pub fn load_captures(app: &tauri::AppHandle) -> Vec<CapturedRequest> {
    let dir = match data_dir(app) {
        Ok(d) => d,
        Err(_) => return vec![],
    };
    let path = dir.join("captures.json");
    fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_captures(app: &tauri::AppHandle, caps: &[CapturedRequest]) -> Result<(), String> {
    let dir = data_dir(app)?;
    let text = serde_json::to_string_pretty(caps).map_err(|e| e.to_string())?;
    fs::write(dir.join("captures.json"), text).map_err(|e| format!("写入捕获失败: {e}"))?;

    // 顺带把角色绑定查询 URL 存入活动配置（自动学习参数用）
    let roleauth = caps.iter().rev().find_map(|c| {
        let u = &c.url;
        if u.contains("comm.aci.game.qq.com/main")
            && u.contains("sCloudApiName=ams.gameattr.roleauth")
            && u.contains("operation=query")
        {
            Some(u.clone())
        } else {
            None
        }
    });
    if let Some(url) = roleauth {
        if let Ok(mut cfg) = load_activity_config(app) {
            if cfg.roleauth_query_url.as_deref() != Some(url.as_str()) {
                cfg.roleauth_query_url = Some(url);
                let _ = save_activity_config(app, &cfg);
            }
        }
    }
    Ok(())
}

pub fn load_settings(app: &tauri::AppHandle) -> ClaimSettings {
    let dir = match data_dir(app) {
        Ok(d) => d,
        Err(_) => return ClaimSettings::default(),
    };
    let path = dir.join("settings.json");
    if !path.exists() {
        return ClaimSettings::default();
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(app: &tauri::AppHandle, settings: &ClaimSettings) -> Result<(), String> {
    let dir = data_dir(app)?;
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(dir.join("settings.json"), text).map_err(|e| format!("写入设置失败: {e}"))?;
    Ok(())
}

pub fn load_activity_config(app: &tauri::AppHandle) -> Result<ActivityConfig, String> {
    let dir = data_dir(app)?;
    let path = dir.join("activity_config.json");
    if !path.exists() {
        return Ok(ActivityConfig::default());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("读取活动配置失败: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("解析活动配置失败: {e}"))
}

pub fn save_activity_config(app: &tauri::AppHandle, config: &ActivityConfig) -> Result<(), String> {
    let dir = data_dir(app)?;
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    fs::write(dir.join("activity_config.json"), text)
        .map_err(|e| format!("写入活动配置失败: {e}"))?;
    Ok(())
}

/// 更新单个账号并落盘（按 id 匹配）
pub fn update_account<F: FnOnce(&mut QQAccount)>(
    app: &tauri::AppHandle,
    id: &str,
    f: F,
) -> Result<QQAccount, String> {
    let mut accounts = load_accounts(app)?;
    let acc = accounts
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or_else(|| format!("账号不存在: {id}"))?;
    f(acc);
    let cloned = acc.clone();
    save_accounts(app, &accounts)?;
    Ok(cloned)
}

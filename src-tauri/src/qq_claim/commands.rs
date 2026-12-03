// 每日自动领钻石：Tauri 命令层
use std::collections::HashMap;

use serde::Serialize;
use tauri::Emitter;

use super::ams::{self, AmesClient};
use super::claim;
use super::model::*;
use super::store;

#[derive(Serialize)]
pub struct TemplateSummary {
    pub flow_id: u32,
    pub activity_id: String,
    pub method: String,
    pub url: String,
    pub params: Vec<(String, String)>,
}

#[derive(Serialize)]
pub struct ValidityView {
    pub expired: bool,
    pub i_ret: String,
    pub s_msg: String,
    pub learned_keys: Vec<String>,
}

// ---------- 登录窗口相关命令在 login.rs ----------

#[tauri::command]
pub async fn qq_list_accounts(app: tauri::AppHandle) -> Result<Vec<AccountView>, String> {
    let accounts = store::load_accounts(&app)?;
    Ok(accounts.iter().map(AccountView::from_account).collect())
}

#[tauri::command]
pub async fn qq_delete_account(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let mut accounts = store::load_accounts(&app)?;
    accounts.retain(|a| a.id != id);
    store::save_accounts(&app, &accounts)
}

#[tauri::command]
pub async fn qq_set_account_enabled(
    app: tauri::AppHandle,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    store::update_account(&app, &id, |a| {
        a.enabled = enabled;
    })?;
    Ok(())
}

#[tauri::command]
pub async fn qq_update_account_params(
    app: tauri::AppHandle,
    id: String,
    params: HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    let cleaned: HashMap<String, String> = params
        .into_iter()
        .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
        .collect();
    store::update_account(&app, &id, |a| {
        a.params = cleaned.clone();
        a.needs_binding = cleaned.is_empty();
    })?;
    Ok(cleaned)
}

/// 把抓包请求提炼成模板并存入活动配置（一般由 auto_process_captures 自动完成，
/// 此命令保留用于调试界面手动保存）
#[tauri::command]
pub async fn qq_save_activity_template(
    app: tauri::AppHandle,
    req: CapturedRequest,
) -> Result<TemplateSummary, String> {
    let t = ams::captured_to_template(&req)?;
    let activity_id = t
        .params
        .iter()
        .find(|(k, _)| k == "iActivityId")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| IACTIVITY_ID.to_string());

    let summary = TemplateSummary {
        flow_id: t.flow_id,
        activity_id,
        method: t.method.clone(),
        url: t.url.clone(),
        params: t.params.clone(),
    };

    let mut config = store::load_activity_config(&app)?;
    config.templates.insert(t.flow_id, t);
    store::save_activity_config(&app, &config)?;
    Ok(summary)
}

#[tauri::command]
pub async fn qq_get_activity_config(app: tauri::AppHandle) -> Result<ActivityConfig, String> {
    store::load_activity_config(&app)
}

#[tauri::command]
pub async fn qq_delete_activity_template(
    app: tauri::AppHandle,
    flow_id: u32,
) -> Result<(), String> {
    let mut config = store::load_activity_config(&app)?;
    config.templates.remove(&flow_id);
    store::save_activity_config(&app, &config)
}

/// 把模板里的大区/角色参数复制到指定账号
/// flow_id 指定用哪个模板；不指定时优先 870282（角色上报，通常带 user_* 参数）
#[tauri::command]
pub async fn qq_apply_template_params(
    app: tauri::AppHandle,
    account_id: String,
    flow_id: Option<u32>,
) -> Result<HashMap<String, String>, String> {
    let config = store::load_activity_config(&app)?;
    let has_nonempty = |t: &RequestTemplate| {
        t.params
            .iter()
            .any(|(k, v)| ACCOUNT_PARAM_KEYS.contains(&k.as_str()) && !v.trim().is_empty())
    };
    let tpl = match flow_id {
        Some(fid) => config
            .templates
            .get(&fid)
            .ok_or_else(|| format!("模板 flow {fid} 不存在"))?,
        None => {
            let mut chosen: Option<&RequestTemplate> = None;
            for fid in [FLOW_BIND, FLOW_CLAIM] {
                if let Some(t) = config.templates.get(&fid) {
                    if has_nonempty(t) {
                        chosen = Some(t);
                        break;
                    }
                }
            }
            match chosen {
                Some(t) => t,
                None => config.templates.values().find(|t| has_nonempty(t)).ok_or_else(
                    || {
                        "所有模板里都没有非空的大区/角色参数（请保存带 user_area/user_roleId 的那条 amesvr 请求，通常是 flow 870282）"
                            .to_string()
                    },
                )?,
            }
        }
    };
    let mut applied = HashMap::new();
    for (k, v) in &tpl.params {
        if ACCOUNT_PARAM_KEYS.contains(&k.as_str()) && !v.trim().is_empty() {
            applied.insert(k.clone(), v.clone());
        }
    }
    if applied.is_empty() {
        return Err(format!(
            "模板 flow {} 里没有非空的大区/角色参数（870844 领取请求的角色字段本来就是空占位）。请用 flow 870282（角色上报）那条模板应用参数",
            tpl.flow_id
        ));
    }
    store::update_account(&app, &account_id, |a| {
        a.params = applied.clone();
        a.needs_binding = false;
    })?;
    Ok(applied)
}

/// 检查登录态有效性（走一次初始化 flow）
#[tauri::command]
pub async fn qq_check_validity(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<ValidityView, String> {
    let accounts = store::load_accounts(&app)?;
    let account = accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let client = AmesClient::new()?;
    let config = store::load_activity_config(&app)?;
    let mut expired = false;
    let mut s_msg = String::new();
    let mut learned = HashMap::new();

    // 初始化 flow：只有抓到过 870872 模板才有意义（默认参数调用只会得到
    // "error actid or flowid" 之类的噪音），没有模板就跳过
    if let Some(tpl) = config.templates.get(&FLOW_INIT) {
        match ams::call_flow(&client, &account, Some(tpl), FLOW_INIT, &config.referer, &[]).await {
            Ok(resp) => {
                if ams::is_login_expired(&resp) {
                    expired = true;
                }
                s_msg = resp.s_msg.clone();
                if !expired {
                    ams::extract_account_params(&resp.raw, &mut learned);
                }
            }
            Err(e) => s_msg = e,
        }
    }

    if !expired {
        // 角色绑定查询：自动学习大区/角色参数，顺带检查登录态
        if let Some(qurl) = &config.roleauth_query_url {
            match ams::learn_role_params(&client, &account, qurl, &config.referer).await {
                Ok((role_learned, diag)) => {
                    for (k, v) in role_learned {
                        learned.entry(k).or_insert(v);
                    }
                    const LOGIN_MARKERS: &[&str] = &[
                        "请登录",
                        "请先登录",
                        "未登录",
                        "登录失效",
                        "登录态失效",
                        "not login",
                    ];
                    let diag_lower = diag.to_lowercase();
                    if LOGIN_MARKERS
                        .iter()
                        .any(|m| diag_lower.contains(&m.to_lowercase()))
                    {
                        expired = true;
                        s_msg = "登录态已失效，请重新扫码登录".to_string();
                    }
                }
                Err(e) => s_msg = e,
            }
        }
    }

    let learned_keys: Vec<String> = learned.keys().cloned().collect();
    if expired || !learned.is_empty() {
        store::update_account(&app, &account_id, |a| {
            a.needs_relogin = expired;
            for (k, v) in learned {
                a.params.entry(k).or_insert(v);
            }
            if !learned_keys.is_empty() {
                a.needs_binding = false;
            }
        })?;
    }
    Ok(ValidityView {
        expired,
        i_ret: String::new(),
        s_msg,
        learned_keys,
    })
}

#[tauri::command]
pub async fn qq_claim_one(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<ClaimRecord, String> {
    if claim::is_busy() {
        return Err("已有领取任务在执行".to_string());
    }
    let accounts = store::load_accounts(&app)?;
    let account = accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| "账号不存在".to_string())?;
    let client = AmesClient::new()?;
    Ok(claim::claim_account(&app, &client, &account, "manual").await)
}

/// 后台任务形式领取全部账号，进度通过事件推送（qq-claim-progress / qq-claim-done）
#[tauri::command]
pub async fn qq_claim_all(
    app: tauri::AppHandle,
    source: Option<String>,
) -> Result<bool, String> {
    if claim::is_busy() {
        return Err("已有领取任务在执行".to_string());
    }
    let src = source.unwrap_or_else(|| "manual".to_string());
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = claim::claim_all(&app2, &src).await;
    });
    Ok(true)
}

#[tauri::command]
pub async fn qq_list_records(
    app: tauri::AppHandle,
    limit: Option<usize>,
    only_ok: Option<bool>,
) -> Result<Vec<ClaimRecord>, String> {
    let mut records = store::load_records(&app)?;
    records.reverse(); // 最新在前
    if only_ok.unwrap_or(false) {
        records.retain(|r| r.ok);
    }
    let limit = limit.unwrap_or(100).min(500);
    records.truncate(limit);
    Ok(records)
}

#[tauri::command]
pub async fn qq_get_settings(app: tauri::AppHandle) -> Result<ClaimSettings, String> {
    Ok(store::load_settings(&app))
}

#[tauri::command]
pub async fn qq_save_settings(
    app: tauri::AppHandle,
    settings: ClaimSettings,
) -> Result<(), String> {
    store::save_settings(&app, &settings)?;
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let launch = app.autolaunch();
        if settings.autostart {
            launch.enable().map_err(|e| format!("开启自启失败: {e}"))?;
        } else {
            launch.disable().map_err(|e| format!("关闭自启失败: {e}"))?;
        }
    }
    let _ = app.emit("qq-settings-changed", serde_json::json!({}));
    Ok(())
}

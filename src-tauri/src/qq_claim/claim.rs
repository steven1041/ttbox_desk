// 每日自动领钻石：领取编排
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::Emitter;

use super::ams::{self, AmesClient};
use super::model::*;
use super::store;

/// 防止领取任务并发执行
static CLAIM_BUSY: AtomicBool = AtomicBool::new(false);

pub struct ClaimBusyGuard;

impl ClaimBusyGuard {
    pub fn acquire() -> Option<Self> {
        CLAIM_BUSY
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for ClaimBusyGuard {
    fn drop(&mut self) {
        CLAIM_BUSY.store(false, Ordering::SeqCst);
    }
}

pub fn is_busy() -> bool {
    CLAIM_BUSY.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimOutcome {
    pub ok: bool,
    pub already: bool,
    pub message: String,
    pub needs_relogin: bool,
    pub needs_binding: bool,
}

fn apply_claim_response(resp: &ams::AmesResponse, outcome: &mut ClaimOutcome) {
    if ams::is_login_expired(resp) {
        outcome.needs_relogin = true;
        outcome.message = "登录态已失效，请重新扫码登录".to_string();
    } else if resp.i_ret == "0" {
        outcome.ok = true;
        outcome.already = resp.s_msg.contains("已") && resp.s_msg.contains("领");
        outcome.message = if resp.s_msg.is_empty() {
            "领取成功".to_string()
        } else {
            resp.s_msg.clone()
        };
    } else {
        // "您的资格已经用尽" 等文案 = 今天已经领过，视为成功（已领状态）
        let used_up = resp.s_msg.contains("资格")
            && (resp.s_msg.contains("用尽")
                || resp.s_msg.contains("用完")
                || resp.s_msg.contains("已经"));
        let already_claimed = resp.s_msg.contains("已领取")
            || resp.s_msg.contains("已经领取")
            || resp.s_msg.contains("今日已领")
            || resp.s_msg.contains("领取过");
        if used_up || already_claimed {
            outcome.ok = true;
            outcome.already = true;
            outcome.message = "您今日已经领取过了！".to_string();
            return;
        }
        outcome.message = if !resp.s_msg.is_empty() {
            resp.s_msg.clone()
        } else if resp.i_ret.is_empty() {
            format!("响应无法识别: {}", resp.raw_head)
        } else {
            format!("接口返回 iRet={} (响应: {})", resp.i_ret, resp.raw_head)
        };
        if resp.s_msg.contains("验证码") {
            outcome.message = "触发验证码，请去活动页手动领取一次".to_string();
        }
    }
}

/// 服务器提示像是"没绑定/没选择角色"
fn looks_like_need_bind(msg: &str) -> bool {
    msg.contains("角色")
        && (msg.contains("选择")
            || msg.contains("绑定")
            || msg.contains("上传")
            || msg.contains("提交"))
        || (msg.contains("大区") && (msg.contains("选择") || msg.contains("绑定")))
}

/// 对单个账号执行一次完整领取流程，落库并返回记录
pub async fn claim_account(
    app: &tauri::AppHandle,
    client: &AmesClient,
    account: &QQAccount,
    source: &str,
) -> ClaimRecord {
    let mut acct = account.clone();
    let config = store::load_activity_config(app).unwrap_or_default();
    let now = chrono::Local::now();
    let date = now.format("%Y-%m-%d").to_string();
    let time = now.format("%H:%M:%S").to_string();

    let mut outcome = ClaimOutcome {
        ok: false,
        already: false,
        message: String::new(),
        needs_relogin: false,
        needs_binding: false,
    };

    if !acct.has_valid_cookie() {
        outcome.needs_relogin = true;
        outcome.message = "缺少登录态，请重新扫码登录".to_string();
    } else {
        // 1) 初始化 flow（best-effort）：验证登录态 + 尝试学习账号参数
        // （没有 870872 模板时跳过——默认参数调用只会得到 flow 不存在的噪音）
        if let Some(init_tpl) = config.templates.get(&FLOW_INIT) {
            if let Ok(resp) =
                ams::call_flow(client, &acct, Some(init_tpl), FLOW_INIT, &config.referer, &[]).await
            {
                if ams::is_login_expired(&resp) {
                    outcome.needs_relogin = true;
                    outcome.message = "登录态已失效，请重新扫码登录".to_string();
                } else if acct.params.is_empty() {
                    let mut learned = HashMap::new();
                    ams::extract_account_params(&resp.raw, &mut learned);
                    if !learned.is_empty() {
                        acct.params = learned;
                    }
                }
            }
        }

        if !outcome.needs_relogin {
            // 2) 检查账号参数是否齐全
            let claim_tpl = config.templates.get(&FLOW_CLAIM);
            let missing = ams::missing_account_keys(claim_tpl, &acct.params);
            if !missing.is_empty() {
                outcome.needs_binding = true;
                outcome.message = format!(
                    "缺少角色参数（{}）：请在登录窗口里用该账号扫码登录，并在活动页点一次领取（选完大区/角色后参数会自动学习）",
                    missing.join("、")
                );
            } else {
                // 3) 领取
                match ams::call_flow(client, &acct, claim_tpl, FLOW_CLAIM, &config.referer, &[])
                    .await
                {
                    Ok(resp) => {
                        apply_claim_response(&resp, &mut outcome);
                        // 像是"未绑定角色" → 自动用 870282 上报角色后重试一次领取
                        if !outcome.ok
                            && !outcome.needs_relogin
                            && looks_like_need_bind(&outcome.message)
                        {
                            if let Some(bt) = config.templates.get(&FLOW_BIND) {
                                if !acct.params.is_empty() {
                                    match ams::call_flow(
                                        client,
                                        &acct,
                                        Some(bt),
                                        FLOW_BIND,
                                        &config.referer,
                                        &[],
                                    )
                                    .await
                                    {
                                        Ok(bind_resp) if bind_resp.i_ret == "0" => {
                                            match ams::call_flow(
                                                client,
                                                &acct,
                                                claim_tpl,
                                                FLOW_CLAIM,
                                                &config.referer,
                                                &[],
                                            )
                                            .await
                                            {
                                                Ok(resp2) => {
                                                    apply_claim_response(&resp2, &mut outcome);
                                                    if outcome.ok {
                                                        outcome.message =
                                                            format!("{}（已自动上报角色）", outcome.message);
                                                    }
                                                }
                                                Err(e) => {
                                                    outcome.message = format!("重试领取失败: {e}");
                                                }
                                            }
                                        }
                                        Ok(bind_resp) => {
                                            outcome.message = format!(
                                                "自动上报角色未成功: {}",
                                                if bind_resp.s_msg.is_empty() {
                                                    format!("iRet={}", bind_resp.i_ret)
                                                } else {
                                                    bind_resp.s_msg.clone()
                                                }
                                            );
                                        }
                                        Err(e) => {
                                            outcome.message = format!("自动上报角色请求失败: {e}");
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        outcome.message = format!("请求失败: {e}");
                    }
                }
            }
        }
    }

    // 4) 落库
    acct.needs_relogin = outcome.needs_relogin;
    acct.needs_binding = outcome.needs_binding;
    acct.last_claim_date = Some(date.clone());
    acct.last_claim_ok = outcome.ok;
    acct.last_claim_msg = outcome.message.clone();

    let record = ClaimRecord {
        id: uuid::Uuid::new_v4().to_string(),
        account_id: acct.id.clone(),
        uin: acct.uin.clone(),
        nickname: acct.nickname.clone(),
        date,
        time,
        ok: outcome.ok,
        already: outcome.already,
        message: outcome.message.clone(),
        source: source.to_string(),
    };

    let _ = store::update_account(app, &acct.id, |a| {
        *a = acct.clone();
    });
    let _ = store::append_record(app, record.clone());

    record
}

/// 顺序领取所有启用的账号，通过事件推送进度
pub async fn claim_all(app: &tauri::AppHandle, source: &str) -> Result<usize, String> {
    let _guard = ClaimBusyGuard::acquire().ok_or_else(|| "已有领取任务在执行".to_string())?;

    let settings = store::load_settings(app);
    let accounts = store::load_accounts(app)?;
    let enabled: Vec<QQAccount> = accounts.into_iter().filter(|a| a.enabled).collect();
    let total = enabled.len();
    if total == 0 {
        return Ok(0);
    }

    let client = AmesClient::new()?;
    for (i, acc) in enabled.iter().enumerate() {
        let record = claim_account(app, &client, acc, source).await;
        let _ = app.emit(
            "qq-claim-progress",
            serde_json::json!({
                "index": i + 1,
                "total": total,
                "uin": record.uin,
                "nickname": record.nickname,
                "ok": record.ok,
                "already": record.already,
                "message": record.message,
            }),
        );
        if i + 1 < total {
            // 账号间随机延迟：手动触发短延迟，定时任务用配置的长延迟
            let (min, max) = if source == "manual" {
                (3u64, 8u64)
            } else {
                (
                    settings.min_gap_seconds.max(1),
                    settings.max_gap_seconds.max(settings.min_gap_seconds.max(1) + 1),
                )
            };
            let secs = rand::Rng::gen_range(&mut rand::thread_rng(), min..=max);
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
        }
    }
    let _ = app.emit(
        "qq-claim-done",
        serde_json::json!({ "total": total, "source": source }),
    );
    Ok(total)
}

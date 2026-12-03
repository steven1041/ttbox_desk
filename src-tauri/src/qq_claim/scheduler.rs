// 每日自动领钻石：应用内定时任务
use tauri::Emitter;
use tauri_plugin_notification::NotificationExt;

use super::claim;
use super::store;

/// 启动后台循环：每 30 秒检查一次是否到了设定的领取时间
pub fn spawn(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;

            let settings = store::load_settings(&app);
            if !settings.scheduler_enabled {
                continue;
            }
            let now = chrono::Local::now();
            let today = now.format("%Y-%m-%d").to_string();
            if settings.last_auto_run_date == today {
                continue;
            }
            let hhmm = now.format("%H:%M").to_string();
            if hhmm.as_str() < settings.claim_time.as_str() {
                continue;
            }

            // 先落盘当天日期，避免重复触发（即使领取失败，当天也不重试，
            // 失败结果通过通知和记录体现）
            let mut s2 = settings.clone();
            s2.last_auto_run_date = today;
            let _ = store::save_settings(&app, &s2);

            let _ = app.emit(
                "qq-auto-claim-started",
                serde_json::json!({ "time": now.to_rfc3339() }),
            );

            let app2 = app.clone();
            let notify = settings.notify_on_failure;
            tauri::async_runtime::spawn(async move {
                let result = claim::claim_all(&app2, "auto").await;
                if let Ok(total) = result {
                    if total == 0 {
                        return;
                    }
                    // 统计当天失败情况
                    if notify {
                        if let Ok(records) = store::load_records(&app2) {
                            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                            let today_recs: Vec<_> = records
                                .iter()
                                .filter(|r| r.date == today && r.source == "auto")
                                .collect();
                            let failed: Vec<String> = today_recs
                                .iter()
                                .filter(|r| !r.ok && !r.already)
                                .map(|r| format!("{}: {}", r.nickname, r.message))
                                .collect();
                            if !failed.is_empty() {
                                let mut body = failed.join("
");
                                if body.chars().count() > 300 {
                                    body = body.chars().take(300).collect();
                                }
                                let _ = app2
                                    .notification()
                                    .builder()
                                    .title("每日领钻石有失败")
                                    .body(&body)
                                    .show();
                            }
                        }
                    }
                }
            });
        }
    });
}

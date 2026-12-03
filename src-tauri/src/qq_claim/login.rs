// 每日自动领钻石：内嵌 WebView 登录窗口 + cookie 捕获 + 抓包桥
// 原理：
// 1. 打开一个独立 WebView 窗口加载活动页，用户在页面里正常扫码登录
// 2. Rust 侧轮询 cookies_for_url 捕获 skey/p_skey（WebView2 CookieManager，httpOnly 也能读）
// 3. 抓包：往页面注入 JS hook XHR/fetch，捕获 amesvr 请求后通过
//    ttbox-bridge.local 伪导航带回 Rust（on_navigation 拦截并取消导航）
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use super::ams::{self, AmesClient};
use super::model::*;
use super::store;

pub const LOGIN_WINDOW_LABEL: &str = "qq-login";
pub const BRIDGE_HOST: &str = "ttbox-bridge.local";

/// 注入页面的请求捕获 hook（所有 frame 都会注入）
/// 关键：milo 的 amesvr 请求是在 postMessage_noflash.html 隐藏 iframe 里发的，
/// 所以 iframe 捕获后要通过 postMessage 中继给父页面，flush 时统一回传
pub const HOOK_JS: &str = r##"(function(){
  if (window.__ttboxHooked) return;
  window.__ttboxHooked = true;
  window.__ttboxCaptures = [];
  var isAms = function(u){
    if (typeof u !== "string") return false;
    if (u.indexOf("/log?") !== -1 || u.indexOf("sCloudApiName=atm") !== -1) return false;
    if (u.indexOf("pingfore") !== -1 || u.indexOf("logs.game") !== -1 || u.indexOf("ac.o2") !== -1) return false;
    if (u.indexOf("ossweb-img") !== -1 || u.indexOf("gtimg") !== -1) return false;
    return u.indexOf("amesvr") !== -1 || u.indexOf("ams.game") !== -1 || u.indexOf("/ams/") !== -1 || u.indexOf(".qq.com/") !== -1;
  };
  // 自动 flush：把新捕获的请求通过桥接导航送回 Rust（只在顶层 frame 发起，
  // 防抖 500ms 让绑定+领取两条请求合并成一次）
  var doFlush = function(){
    try {
      if (window.parent !== window) return;
      var all = window.__ttboxCaptures || [];
      var fresh = all.slice(window.__ttboxFlushed || 0).slice(-10);
      window.__ttboxFlushed = all.length;
      if (!fresh.length) return;
      location.href = "https://ttbox-bridge.local/capture?d=" + encodeURIComponent(JSON.stringify(fresh));
    } catch(e) {}
  };
  window.__ttboxAutoFlush = doFlush;
  var scheduleFlush = function(){
    try {
      if (window.parent !== window) return;
      if (window.__ttboxFlushTimer) return;
      window.__ttboxFlushTimer = setTimeout(function(){
        window.__ttboxFlushTimer = null;
        doFlush();
      }, 500);
    } catch(e) {}
  };
  var rec = function(m,u,b){
    try {
      if (window.__ttboxCaptures.length > 60) return;
      var item = { method: m, url: String(u).slice(0,2500), body: String(b||"").slice(0,2500), t: Date.now() };
      window.__ttboxCaptures.push(item);
      try {
        if (window.parent && window.parent !== window) {
          window.parent.postMessage({ __ttboxCap: item }, "*");
        }
      } catch(e5) {}
      scheduleFlush();
    } catch(e) {}
  };
  try {
    window.addEventListener("message", function(ev){
      try {
        var d = ev && ev.data;
        if (d && d.__ttboxCap && d.__ttboxCap.url) {
          rec(d.__ttboxCap.method, d.__ttboxCap.url, d.__ttboxCap.body);
        }
      } catch(e6) {}
    });
  } catch(e7) {}
  var oo = XMLHttpRequest.prototype.open, os = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function(m,u){ this.__u=u; this.__m=m; return oo.apply(this,arguments); };
  XMLHttpRequest.prototype.send = function(b){ if(isAms(this.__u)) rec(this.__m||"GET", this.__u, b); return os.apply(this,arguments); };
  if (window.fetch) {
    var of = window.fetch;
    window.fetch = function(i, ini){
      try {
        var u = (typeof i === "string") ? i : ((i && i.url) || "");
        if (isAms(u)) rec((ini && ini.method) || "GET", u, ini && ini.body);
      } catch(e) {}
      return of.apply(this, arguments);
    };
  }
})();"##;

/// 把捕获的请求通过伪导航带回 Rust（只发上次 flush 之后新增的）
/// 同时带回页面诊断信息：当前 URL、hook 状态、performance 请求统计、请求主机列表
pub const FLUSH_JS: &str = r##"(function(){
  try {
    var out = [];
    var urlSeen = {};
    var all = window.__ttboxCaptures || [];
    var fresh = all.slice(window.__ttboxFlushed || 0).slice(-10);
    window.__ttboxFlushed = all.length;
    fresh.forEach(function(c){ out.push(c); urlSeen[c.url] = 1; });
    var perfTotal = 0, perfAms = 0;
    var hostCount = {};
    try {
      var entries = performance.getEntriesByType ? (performance.getEntriesByType("resource") || []) : [];
      perfTotal = entries.length;
      var added = 0;
      for (var i = entries.length - 1; i >= 0; i--) {
        var e = entries[i] || {};
        var name = String(e.name || "");
        var host = "";
        try { host = new URL(name).host || ""; } catch (e4) {}
        if (host) hostCount[host] = (hostCount[host] || 0) + 1;
        var isAms = name.indexOf("amesvr") !== -1 || name.indexOf("ams.game") !== -1 || name.indexOf("/ams/") !== -1;
        if (isAms) perfAms++;
        if (isAms && !urlSeen[name] && added < 10) {
          urlSeen[name] = 1;
          out.push({ method: "PERF", url: name.slice(0, 2500), body: "", t: Math.round(e.startTime || 0) });
          added++;
        }
      }
    } catch (e2) {}
    var hosts = Object.keys(hostCount).map(function(h){ return h + "(" + hostCount[h] + ")"; }).slice(0, 15);
    var diag = {
      href: String(location.href).slice(0, 200),
      hooked: !!window.__ttboxHooked,
      capsAll: all.length,
      perfTotal: perfTotal,
      perfAms: perfAms,
      hosts: hosts
    };
    var d = encodeURIComponent(JSON.stringify(out));
    location.href = "https://ttbox-bridge.local/capture?d=" + d + "&diag=" + encodeURIComponent(JSON.stringify(diag));
  } catch(e) {}
})();"##;

/// 登录态捕获成功后，在页面右上角挂一个提示条
pub const BANNER_JS: &str = r##"(function(){
  try {
    var old = document.getElementById("ttbox-banner");
    if (old) old.remove();
    var b = document.createElement("div");
    b.id = "ttbox-banner";
    b.style.cssText = "position:fixed;right:12px;top:12px;z-index:999999;background:#1f9d55;color:#fff;padding:10px 14px;border-radius:8px;font-size:14px;font-family:sans-serif;box-shadow:0 4px 12px rgba(0,0,0,.3);max-width:70%;";
    b.textContent = "TTBox 已捕获登录态，可以关窗了。首次使用请在页面里点一次领取按钮，然后回主窗口抓取参数。";
    document.body.appendChild(b);
  } catch(e) {}
})();"##;

#[derive(Default)]
pub struct LoginState {
    pub captures: Arc<Mutex<Vec<CapturedRequest>>>,
    /// 最近一次 flush 带回的页面诊断信息
    pub last_diag: Arc<Mutex<Option<serde_json::Value>>>,
    /// 每次重新打开窗口 +1，旧轮询任务据此退出
    pub poller_generation: Arc<Mutex<u64>>,
    /// 当前登录用户是否 VIP（打开登录窗口时由前端传入，非VIP限绑1个账号）
    pub is_vip: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FlushResult {
    pub captures: Vec<CapturedRequest>,
    pub diag: Option<serde_json::Value>,
}

#[tauri::command]
pub async fn qq_open_login_window(
    app: tauri::AppHandle,
    state: tauri::State<'_, LoginState>,
    is_vip: Option<bool>,
) -> Result<(), String> {
    state.is_vip.store(is_vip.unwrap_or(false), std::sync::atomic::Ordering::SeqCst);
    let gen = {
        let mut g = state
            .poller_generation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *g += 1;
        *g
    };
    {
        let mut caps = state.captures.lock().unwrap_or_else(|e| e.into_inner());
        caps.clear();
    }

    // 关掉已存在的登录窗口，保证每次是全新会话
    if let Some(w) = app.get_webview_window(LOGIN_WINDOW_LABEL) {
        let _ = w.destroy();
    }

    let captures = state.captures.clone();
    let last_diag = state.last_diag.clone();
    let app_nav = app.clone();
    let blank: url::Url = "about:blank"
        .parse()
        .map_err(|e| format!("URL 解析失败: {e}"))?;

    let builder = WebviewWindowBuilder::new(&app, LOGIN_WINDOW_LABEL, WebviewUrl::External(blank))
        .title("TTBox · QQ 扫码登录")
        .inner_size(1100.0, 820.0)
        .min_inner_size(800.0, 600.0)
        .center()
        // 文档创建前注入 hook，赶在 milo 等页面脚本缓存原生 XHR 方法之前
        .initialization_script_for_all_frames(HOOK_JS)
        .on_navigation(move |url| {
            // 有些活动点领取是整页跳转 amesvr，直接从导航 URL 里记录参数
            if url.to_string().contains("amesvr") {
                if let Ok(mut caps) = captures.lock() {
                    caps.push(CapturedRequest {
                        method: "NAV".to_string(),
                        url: url.to_string().chars().take(2500).collect(),
                        body: String::new(),
                        t: chrono::Utc::now().timestamp_millis() as u64,
                    });
                    let _ = store::save_captures(&app_nav, &caps);
                }
            }
            if url.host_str() == Some(BRIDGE_HOST) {
                let mut new_caps: Vec<CapturedRequest> = vec![];
                let mut diag: Option<serde_json::Value> = None;
                for (k, v) in url.query_pairs() {
                    if k == "d" {
                        if let Ok(arr) = serde_json::from_str::<Vec<CapturedRequest>>(&v) {
                            new_caps = arr;
                        }
                    } else if k == "diag" {
                        diag = serde_json::from_str::<serde_json::Value>(&v).ok();
                    }
                }
                // 全自动：识别绑定/领取请求 → 自动保存模板 → 自动学习该账号的角色参数
                auto_process_captures(&app_nav, &new_caps);
                if let Ok(mut caps) = captures.lock() {
                    for c in new_caps {
                        if !caps.iter().any(|x| x.t == c.t && x.url == c.url) {
                            caps.push(c);
                        }
                    }
                    let _ = store::save_captures(&app_nav, &caps);
                }
                if let Some(dg) = diag {
                    if let Ok(mut slot) = last_diag.lock() {
                        *slot = Some(dg);
                    }
                }
                return false; // 拦截伪导航，页面留在原地
            }
            true
        })
        .on_page_load(|win, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = win.eval(HOOK_JS);
            }
        });

    let win = builder.build().map_err(|e| format!("打开登录窗口失败: {e}"))?;

    // 清掉上一个账号的登录态，保证每个账号都是干净登录
    for _ in 0..10 {
        if win.clear_all_browsing_data().is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let activity: url::Url = ACTIVITY_URL
        .parse()
        .map_err(|e| format!("URL 解析失败: {e}"))?;
    let _ = win.navigate(activity.clone());
    let _ = win.set_focus();

    // cookie 轮询任务
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        for _ in 0..900 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;

            let cur_gen = *app2
                .state::<LoginState>()
                .poller_generation
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if cur_gen != gen {
                return; // 窗口被重新打开过，本轮任务作废
            }

            let Some(win) = app2.get_webview_window(LOGIN_WINDOW_LABEL) else {
                let _ = app2.emit("qq-login-window-closed", serde_json::json!({}));
                return;
            };

            let map: CookieMap = match win.cookies_for_url(activity.clone()) {
                Ok(cs) => {
                    let mut m = CookieMap::new();
                    for c in cs {
                        m.insert(c.name().to_string(), c.value().to_string());
                    }
                    m
                }
                Err(_) => continue,
            };

            let has_skey = map.get("skey").map(|s| !s.is_empty()).unwrap_or(false);
            let has_uin = map.get("uin").map(|s| !s.is_empty()).unwrap_or(false);
            if has_skey && has_uin {
                match finalize_login(&app2, map).await {
                    Ok(uin) => {
                        if let Some(w) = app2.get_webview_window(LOGIN_WINDOW_LABEL) {
                            let _ = w.eval(BANNER_JS);
                        }
                        let _ = app2.emit(
                            "qq-login-success",
                            serde_json::json!({ "uin": uin }),
                        );
                    }
                    Err(e) => {
                        let _ = app2.emit(
                            "qq-login-error",
                            serde_json::json!({ "message": e }),
                        );
                    }
                }
                return;
            }
        }
    });

    Ok(())
}

/// 全自动处理捕获的 amesvr 请求：
/// 1. flow 870282/870844 → 自动保存为模板（无需手动"保存为模板"）
/// 2. 绑定请求(870282)的 body 带 user_checkparam（含 QQ 号）→ 自动把
///    user_* 角色参数学到对应账号上（无需手动"应用参数"）
fn auto_process_captures(app: &tauri::AppHandle, caps: &[CapturedRequest]) {
    for cap in caps {
        if cap.method == "NAV" || cap.method == "PERF" {
            continue;
        }
        let Ok(t) = ams::captured_to_template(cap) else {
            continue;
        };
        if t.flow_id != FLOW_BIND && t.flow_id != FLOW_CLAIM {
            continue;
        }

        // 自动保存模板
        if let Ok(mut cfg) = store::load_activity_config(app) {
            cfg.templates.insert(t.flow_id, t.clone());
            let _ = store::save_activity_config(app, &cfg);
        }

        // 绑定请求：学习角色参数并应用到对应账号
        if t.flow_id == FLOW_BIND {
            let Some(uin) = ams::uin_from_capture(&t.raw_url, &t.raw_body) else {
                continue;
            };
            let mut learned = HashMap::new();
            for (k, v) in url::form_urlencoded::parse(cap.body.as_bytes()) {
                let (k, v) = (k.into_owned(), v.into_owned());
                if ACCOUNT_PARAM_KEYS.contains(&k.as_str()) && !v.trim().is_empty() {
                    learned.insert(k, v);
                }
            }
            if learned.is_empty() {
                continue;
            }
            let Ok(accounts) = store::load_accounts(app) else {
                continue;
            };
            let Some(acc) = accounts.iter().find(|a| a.uin == uin) else {
                continue;
            };
            let acc_id = acc.id.clone();
            let keys: Vec<String> = learned.keys().cloned().collect();
            if store::update_account(app, &acc_id, |a| {
                for (k, v) in &learned {
                    a.params.insert(k.clone(), v.clone());
                }
                a.needs_binding = false;
            })
            .is_ok()
            {
                let _ = app.emit(
                    "qq-params-autolearned",
                    serde_json::json!({ "uin": uin, "keys": keys }),
                );
            }
        }
    }
}

#[tauri::command]
pub async fn qq_close_login_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(LOGIN_WINDOW_LABEL) {
        let _ = w.destroy();
    }
    let _ = app.emit("qq-login-window-closed", serde_json::json!({}));
    Ok(())
}

#[tauri::command]
pub async fn qq_is_login_window_open(app: tauri::AppHandle) -> Result<bool, String> {
    Ok(app.get_webview_window(LOGIN_WINDOW_LABEL).is_some())
}

/// 把捕获的 amesvr 请求带回来（触发页面里的 flush，然后返回捕获列表）
#[tauri::command]
pub async fn qq_flush_capture(
    app: tauri::AppHandle,
    state: tauri::State<'_, LoginState>,
) -> Result<FlushResult, String> {
    let win = app
        .get_webview_window(LOGIN_WINDOW_LABEL)
        .ok_or_else(|| "登录窗口未打开".to_string())?;
    let _ = win.eval(HOOK_JS); // 防御性补注入（hook 若已存在会被标记拦住）
    let _ = win.eval(FLUSH_JS);
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    Ok(FlushResult {
        captures: state
            .captures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        diag: state.last_diag.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    })
}

/// 从 cookie 落库：已存在同 uin 账号则更新 cookie，否则新建
async fn finalize_login(app: &tauri::AppHandle, cookies: CookieMap) -> Result<String, String> {
    let uin_raw = cookies
        .get("uin")
        .cloned()
        .ok_or_else(|| "cookie 里没有 uin".to_string())?;
    let digits = uin_raw.trim_start_matches('o');
    let uin_num: u64 = digits
        .parse()
        .map_err(|_| format!("uin 格式异常: {uin_raw}"))?;
    let uin = uin_num.to_string();

    let now_s = chrono::Local::now().to_rfc3339();
    let mut accounts = store::load_accounts(app)?;
    let nickname_default;
    let account = match accounts.iter_mut().find(|a| a.uin == uin) {
        Some(a) => {
            a.cookies = cookies;
            a.cookies_updated_at = now_s;
            a.needs_relogin = false;
            nickname_default = a.nickname.clone();
            a.clone()
        }
        None => {
            // 非VIP会员只能绑定一个QQ账号（更新已有账号不受限）
            let is_vip = app
                .state::<LoginState>()
                .is_vip
                .load(std::sync::atomic::Ordering::SeqCst);
            if !is_vip && !accounts.is_empty() {
                return Err(
                    "非VIP会员只能绑定 1 个QQ账号：升级VIP后无限制，或先在主界面删除现有账号"
                        .to_string(),
                );
            }
            let a = QQAccount {
                id: uuid::Uuid::new_v4().to_string(),
                uin: uin.clone(),
                nickname: uin.clone(),
                cookies,
                enabled: true,
                needs_relogin: false,
                needs_binding: false,
                params: HashMap::new(),
                added_at: now_s.clone(),
                cookies_updated_at: now_s,
                last_claim_date: None,
                last_claim_ok: false,
                last_claim_msg: String::new(),
            };
            nickname_default = a.nickname.clone();
            accounts.push(a.clone());
            a
        }
    };
    store::save_accounts(app, &accounts)?;

    let _ = nickname_default;

    // 异步补昵称 + 尝试初始化检查/学习参数，不阻塞登录成功事件
    let app3 = app.clone();
    let account2 = account.clone();
    tauri::async_runtime::spawn(async move {
        let client = match AmesClient::new() {
            Ok(c) => c,
            Err(_) => return,
        };
        // 昵称
        if account2.nickname == account2.uin {
            if let Some(nick) = fetch_nickname(&client, &account2.uin).await {
                let _ = store::update_account(&app3, &account2.id, |a| {
                    a.nickname = nick;
                });
            }
        }
        // 870872 初始化：验证登录态 + 学习账号参数
        let config = match store::load_activity_config(&app3) {
            Ok(c) => c,
            Err(_) => return,
        };
        let tpl = config.templates.get(&FLOW_INIT);
        if let Ok(resp) = ams::call_flow(&client, &account2, tpl, FLOW_INIT, &config.referer, &[])
            .await
        {
            if ams::is_login_expired(&resp) {
                let _ = store::update_account(&app3, &account2.id, |a| {
                    a.needs_relogin = true;
                });
            } else {
                let mut learned = HashMap::new();
                ams::extract_account_params(&resp.raw, &mut learned);
                if !learned.is_empty() {
                    let _ = store::update_account(&app3, &account2.id, |a| {
                        for (k, v) in learned {
                            a.params.entry(k).or_insert(v);
                        }
                        a.needs_binding = false;
                    });
                }
            }
        }
        // 角色绑定查询：自动学习大区/角色参数
        if let Some(qurl) = &config.roleauth_query_url {
            match ams::learn_role_params(&client, &account2, qurl, &config.referer).await {
                Ok((learned, _diag)) => {
                    if !learned.is_empty() {
                        let _ = store::update_account(&app3, &account2.id, |a| {
                            for (k, v) in learned {
                                a.params.entry(k).or_insert(v);
                            }
                            a.needs_binding = false;
                        });
                    }
                }
                Err(e) => println!("角色参数自动学习失败: {e}"),
            }
        }
    });

    Ok(uin)
}

/// 通过 qzone portrait 接口拿昵称（拿不到就用 uin）
async fn fetch_nickname(client: &AmesClient, uin: &str) -> Option<String> {
    let url = format!("https://r.qzone.qq.com/fcg-bin/cgi_get_portrait.fcg?uins={uin}");
    let bytes = client
        .http
        .get(&url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .bytes()
        .await
        .ok()?;
    let (decoded, _, _) = encoding_rs::GBK.decode(&bytes);
    let start = decoded.find('(')?;
    let end = decoded.rfind(')')?;
    if end < start {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&decoded[start + 1..end]).ok()?;
    let arr = v.get(uin)?.as_array()?;
    // 数组结构没有官方文档，启发式：跳过纯数字/空串/占位符，取第一个像昵称的字符串
    for item in arr.iter().skip(1) {
        if let Some(s) = item.as_str() {
            let t = s.trim();
            if t.is_empty()
                || t.chars().all(|c| c.is_ascii_digit())
                || t == "-1"
                || t.starts_with('-')
                || t.contains("qlogo")
            {
                continue;
            }
            if t.chars().count() <= 32 {
                return Some(t.to_string());
            }
        }
    }
    None
}

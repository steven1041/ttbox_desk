// 每日自动领钻石：AMS 接口封装（g_tk 计算 + amesvr 请求）
use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::model::*;

/// g_tk：由 skey 哈希得到（QQ 公开算法）
pub fn g_tk(skey: &str) -> u32 {
    let mut hash: u32 = 5381;
    for b in skey.bytes() {
        hash = hash.wrapping_add(hash << 5).wrapping_add(b as u32);
    }
    hash & 0x7fff_ffff
}

pub const USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 6) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36";

pub struct AmesClient {
    pub http: reqwest::Client,
}

impl AmesClient {
    pub fn new() -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| format!("构建 HTTP 客户端失败: {e}"))?;
        Ok(Self { http })
    }
}

fn value_to_string(v: &Value) -> String {
    v.as_str()
        .map(|s| s.to_string())
        .or_else(|| v.as_i64().map(|n| n.to_string()))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize)]
pub struct AmesResponse {
    pub i_ret: String,
    pub s_msg: String,
    #[serde(skip_serializing)]
    pub raw: Value,
    /// 原始响应前 200 字符（诊断用）
    #[serde(skip_serializing)]
    pub raw_head: String,
}

/// 解析 amesvr 响应（兼容 JSONP 包裹）
pub fn parse_amesvr_text(text: &str) -> Result<AmesResponse, String> {
    let s = text.trim();
    let start = s
        .find('{')
        .ok_or_else(|| format!("响应不是 JSON: {}", head(s, 120)))?;
    let end = s
        .rfind('}')
        .ok_or_else(|| format!("响应不是 JSON: {}", head(s, 120)))?;
    if end < start {
        return Err(format!("响应格式异常: {}", head(s, 120)));
    }
    let v: Value = serde_json::from_str(&s[start..=end])
        .map_err(|e| format!("JSON 解析失败: {e} | 原文: {}", head(s, 200)))?;
    // 兼容两种返回结构：
    // 顶层 { iRet, sMsg } 或嵌套 { ret, msg, flowRet: { iRet, sMsg } }（tiantang 活动）
    let i_ret = v
        .get("iRet")
        .map(value_to_string)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            v.get("flowRet")
                .and_then(|f| f.get("iRet"))
                .map(value_to_string)
        })
        .unwrap_or_default();
    let s_msg = ["sMsg", "msg"]
        .iter()
        .find_map(|k| v.get(*k).map(value_to_string).filter(|s| !s.is_empty()))
        .or_else(|| {
            v.get("flowRet")
                .and_then(|f| f.get("sMsg"))
                .map(value_to_string)
        })
        .unwrap_or_default();
    Ok(AmesResponse {
        i_ret,
        s_msg,
        raw: v,
        raw_head: head(s, 200),
    })
}

fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// 判断响应是否为登录态失效
pub fn is_login_expired(resp: &AmesResponse) -> bool {
    let m = &resp.s_msg;
    (m.contains("登录")
        && (m.contains("请") || m.contains("未") || m.contains("失效") || m.contains("过期")))
        || m.contains("身份验证")
        || m.contains("重新登录")
}

fn cookie_header(cookies: &CookieMap) -> String {
    const ORDER: &[&str] = &[
        "uin",
        "luin",
        "skey",
        "lskey",
        "p_skey",
        "ptui_loginuin",
        "superkey",
        "qrspeed",
    ];
    let mut parts: Vec<String> = vec![];
    for k in ORDER {
        if let Some(v) = cookies.get(*k) {
            if !v.is_empty() {
                parts.push(format!("{k}={v}"));
            }
        }
    }
    for (k, v) in cookies.iter() {
        if !ORDER.contains(&k.as_str()) && !v.is_empty() {
            parts.push(format!("{k}={v}"));
        }
    }
    parts.join("; ")
}

fn origin_of(referer: &str) -> String {
    match url::Url::parse(referer) {
        Ok(u) => u.origin().ascii_serialization(),
        Err(_) => referer.to_string(),
    }
}

/// 模板里缺少的账号参数（领取前必须补齐）
/// 只有模板里【非空】的账号参数才要求覆盖；空占位（如 sArea=）不阻塞
pub fn missing_account_keys(
    template: Option<&RequestTemplate>,
    acct_params: &HashMap<String, String>,
) -> Vec<String> {
    match template {
        None => vec!["领取模板未抓取".to_string()],
        Some(t) => {
            let mut miss: Vec<String> = vec![];
            for (k, v) in &t.params {
                let is_acct_key = ACCOUNT_PARAM_KEYS.contains(&k.as_str());
                let filled = !v.trim().is_empty();
                if is_acct_key
                    && filled
                    && !acct_params.contains_key(k)
                    && !miss.contains(k)
                {
                    miss.push(k.clone());
                }
            }
            miss
        }
    }
}

fn serialize_pairs(params: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .finish()
}

/// sMiloTag 里嵌着抓包账号的 QQ 号（如 o0109382921），替换成当前账号的
fn fix_milo_tag(url: &str, uin: &str) -> String {
    if uin.is_empty() {
        return url.to_string();
    }
    let Some(tag_pos) = url.find("sMiloTag=") else {
        return url.to_string();
    };
    let seg_start = tag_pos + "sMiloTag=".len();
    let seg = &url[seg_start..];
    let Some(o_pos) = seg.find("-o") else {
        return url.to_string();
    };
    let digits_start = o_pos + 2;
    let rest = &seg[digits_start..];
    let digits_end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits_end == 0 {
        return url.to_string();
    }
    let mut out = String::with_capacity(url.len() + uin.len());
    out.push_str(&url[..seg_start + digits_start]);
    out.push_str(uin);
    out.push_str(&rest[digits_end..]);
    out
}

/// 把抓包请求提炼成请求模板（flow_id 从 iFlowId 解析）
pub fn captured_to_template(req: &CapturedRequest) -> Result<RequestTemplate, String> {
    let parsed = url::Url::parse(&req.url).map_err(|e| format!("URL 解析失败: {e}"))?;
    let mut params: Vec<(String, String)> = vec![];
    if let Some(q) = parsed.query() {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            params.push((k.into_owned(), v.into_owned()));
        }
    }
    for (k, v) in url::form_urlencoded::parse(req.body.as_bytes()) {
        params.push((k.into_owned(), v.into_owned()));
    }
    let flow_id = params
        .iter()
        .find(|(k, _)| k == "iFlowId")
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .ok_or_else(|| "请求里没有 iFlowId，不是有效的 amesvr 请求".to_string())?;
    let base = format!("{}{}", parsed.origin().ascii_serialization(), parsed.path());
    Ok(RequestTemplate {
        flow_id,
        method: req.method.to_uppercase(),
        url: base,
        params,
        raw_url: req.url.clone(),
        raw_body: req.body.clone(),
    })
}

/// 从抓包里识别所属 QQ 号：优先 sMiloTag 的 o<uin>，其次 user_checkparam 的第3段
pub fn uin_from_capture(raw_url: &str, raw_body: &str) -> Option<String> {
    if let Some(pos) = raw_url.find("sMiloTag=") {
        let seg = &raw_url[pos + "sMiloTag=".len()..];
        if let Some(o) = seg.find("-o") {
            let rest = &seg[o + 2..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                if let Ok(n) = digits.parse::<u64>() {
                    return Some(n.to_string());
                }
            }
        }
    }
    for (k, v) in url::form_urlencoded::parse(raw_body.as_bytes()) {
        if k == "user_checkparam" {
            // 格式: tiantang|yes|<uin>|<area>|<roleIds...>
            if let Some(uin) = v.split('|').nth(2) {
                if !uin.trim().is_empty() {
                    return Some(uin.trim().to_string());
                }
            }
        }
    }
    None
}

/// 把 URL 里的 callback 参数值替换掉（JSONP 回调名随意）
fn replace_callback_param(url: &str, value: &str) -> String {
    if let Some(pos) = url.find("callback=") {
        let start = pos + "callback=".len();
        let end = url[start..]
            .find('&')
            .map(|i| start + i)
            .unwrap_or(url.len());
        return format!("{}{}{}", &url[..start], value, &url[end..]);
    }
    format!("{url}&callback={value}")
}

/// 从角色查询响应 JSON 里递归提取大区/角色信息（键名做宽松映射，优先取第一个）
fn extract_role_info(v: &Value, out: &mut HashMap<String, String>) {
    const MAP: &[(&str, &str)] = &[
        ("area", "user_area"),
        ("areaId", "user_area"),
        ("areaName", "user_areaName"),
        ("roleId", "user_roleId"),
        ("roleName", "user_roleName"),
        ("roleLevel", "user_roleLevel"),
    ];
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let mut mapped: Option<String> = None;
                for (src, dst) in MAP {
                    if k.eq_ignore_ascii_case(src) {
                        mapped = Some(dst.to_string());
                        break;
                    }
                }
                if mapped.is_none() && ACCOUNT_PARAM_KEYS.contains(&k.as_str()) {
                    mapped = Some(k.clone());
                }
                if let Some(dst) = mapped {
                    let sval = val
                        .as_str()
                        .map(|s| s.to_string())
                        .or_else(|| val.as_i64().map(|n| n.to_string()));
                    if let Some(s) = sval {
                        if !s.trim().is_empty() {
                            out.entry(dst).or_insert(s);
                            continue;
                        }
                    }
                }
                extract_role_info(val, out);
            }
        }
        Value::Array(a) => {
            for item in a {
                extract_role_info(item, out);
            }
        }
        _ => {}
    }
}

/// 用角色绑定查询接口（roleauth operation=query）学习账号的大区/角色参数
/// 成功返回学习到的参数；raw_head 为响应诊断信息
pub async fn learn_role_params(
    client: &AmesClient,
    account: &QQAccount,
    query_url: &str,
    referer: &str,
) -> Result<(HashMap<String, String>, String), String> {
    let url = replace_callback_param(query_url, "ttboxCB");
    let cookie = cookie_header(&account.cookies);
    let resp = client
        .http
        .get(&url)
        .header("Cookie", &cookie)
        .header("Referer", referer)
        .send()
        .await
        .map_err(|e| format!("网络请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("读取响应失败: {e}"))?;
    if status.as_u16() >= 400 {
        return Err(format!("HTTP {status}: {}", head(&text, 120)));
    }
    let parsed = parse_amesvr_text(&text)?;
    let mut learned = HashMap::new();
    extract_role_info(&parsed.raw, &mut learned);
    Ok((learned, parsed.raw_head))
}

/// 模板参数里的账号个性化值：非空的属于抓包那个账号，丢弃；
/// 空占位（如 sArea=、roleid=）原样保留；再补上当前账号自己的值
fn apply_account_params(
    mut pairs: Vec<(String, String)>,
    account: &QQAccount,
) -> Vec<(String, String)> {
    pairs.retain(|(k, v)| !(ACCOUNT_PARAM_KEYS.contains(&k.as_str()) && !v.trim().is_empty()));
    for k in ACCOUNT_PARAM_KEYS {
        if let Some(v) = account.params.get(*k) {
            if !v.trim().is_empty() {
                pairs.retain(|(pk, _)| pk != *k);
                pairs.push((k.to_string(), v.clone()));
            }
        }
    }
    pairs
}

/// 调用一次 amesvr flow
pub async fn call_flow(
    client: &AmesClient,
    account: &QQAccount,
    template: Option<&RequestTemplate>,
    flow_id: u32,
    referer: &str,
    extra: &[(String, String)],
) -> Result<AmesResponse, String> {
    // 组装请求：优先用原始抓包的 URL+body 原样回放（保留 query/body 的原始划分，
    // 例如 sSDID 等会话参数必须在 query 上），只把角色字段替换成当前账号的
    let mut params: Vec<(String, String)>;
    let url: String;
    let method: String;
    match template {
        Some(t) if !t.raw_url.is_empty() => {
            url = fix_milo_tag(&t.raw_url, &account.uin);
            method = t.method.clone();
            params = if t.raw_body.is_empty() {
                vec![]
            } else {
                url::form_urlencoded::parse(t.raw_body.as_bytes())
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            };
            params = apply_account_params(params, account);
        }
        Some(t) => {
            // 旧版模板（无 raw 字段）：合并参数整体回放
            url = t.url.clone();
            method = t.method.clone();
            params = apply_account_params(t.params.clone(), account);
        }
        None => {
            url = AMS_HOST.to_string();
            method = "POST".to_string();
            params = vec![
                ("e_code".to_string(), "0".to_string()),
                ("iActivityId".to_string(), IACTIVITY_ID.to_string()),
                ("iFlowId".to_string(), flow_id.to_string()),
            ];
        }
    }
    for (k, v) in extra {
        params.retain(|(pk, _)| pk != k);
        params.push((k.clone(), v.clone()));
    }
    // g_tk 由 skey 派生，每个账号不同：模板里带的（抓包账号的）必须替换成本账号的
    if let Some(skey) = account.cookies.get("skey") {
        if !skey.is_empty() {
            let tk = g_tk(skey).to_string();
            params.retain(|(k, _)| k != "g_tk");
            params.push(("g_tk".to_string(), tk));
        }
    }

    let cookie = cookie_header(&account.cookies);
    let is_get = method.eq_ignore_ascii_case("GET");
    let request = if is_get {
        let qs = serialize_pairs(&params);
        let full = if url.contains('?') {
            format!("{url}&{qs}")
        } else {
            format!("{url}?{qs}")
        };
        client
            .http
            .get(&full)
            .header("Cookie", &cookie)
            .header("Referer", referer)
            .header("X-Requested-With", "XMLHttpRequest")
            .send()
    } else {
        client
            .http
            .post(&url)
            .header("Cookie", &cookie)
            .header("Referer", referer)
            .header("Origin", origin_of(referer))
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&params)
            .send()
    };

    let resp = request
        .await
        .map_err(|e| format!("网络请求失败: {e}"))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取响应失败: {e}"))?;
    if status.as_u16() >= 400 {
        return Err(format!("HTTP {status}: {}", head(&text, 120)));
    }
    parse_amesvr_text(&text)
}

/// 在响应 JSON 里递归查找账号参数（登录后自动学习大区/角色）
pub fn extract_account_params(v: &Value, out: &mut HashMap<String, String>) {
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                if ACCOUNT_PARAM_KEYS.contains(&k.as_str()) {
                    if let Some(s) = val.as_str() {
                        if !s.is_empty() {
                            out.insert(k.clone(), s.to_string());
                            continue;
                        }
                    }
                }
                extract_account_params(val, out);
            }
        }
        Value::Array(a) => {
            for item in a {
                extract_account_params(item, out);
            }
        }
        _ => {}
    }
}

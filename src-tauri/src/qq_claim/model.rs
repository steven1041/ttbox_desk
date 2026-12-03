// 每日自动领钻石：数据模型
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 活动页地址（登录窗口加载它，HTTP 请求 Referer 也用它）
pub const ACTIVITY_URL: &str = "https://tiantang.qq.com/act/a20220706bdsj/index.html";
/// AMS 后端默认地址
pub const AMS_HOST: &str = "https://x6m5.ams.game.qq.com/ams/ame/amesvr";
pub const IACTIVITY_ID: &str = "483861";

/// flow：初始化/状态检查（返回手机绑定状态等）
pub const FLOW_INIT: u32 = 870872;
/// flow：每日领取
pub const FLOW_CLAIM: u32 = 870844;
/// flow：绑定大区/角色
#[allow(dead_code)]
pub const FLOW_BIND: u32 = 870282;

/// 账号个性化参数（每个 QQ 号不同，领取时必须用本账号的值）
/// 包含两类命名：标准 AMS 大区角色键 + 该活动实际使用的 user_* / 小写键
pub const ACCOUNT_PARAM_KEYS: &[&str] = &[
    "sArea",
    "sAreaName",
    "sRoleId",
    "sRoleName",
    "sPlugTypeId",
    "sPlugId",
    "sRoleJob",
    "iAreaId",
    "iWorldId",
    "sWorldId",
    "sWorldName",
    "sServerId",
    "sServerName",
    // tiantang 活动实际捕获到的键名
    "user_area",
    "user_areaName",
    "user_roleId",
    "user_roleName",
    "user_roleLevel",
    "user_sex",
    "user_checkparam",
    "user_md5str",
    // 表单里的小写占位键（有些活动会填值）
    "areaid",
    "areaname",
    "roleid",
    "rolename",
    "rolelevel",
];

pub type CookieMap = HashMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QQAccount {
    pub id: String,
    pub uin: String,
    pub nickname: String,
    #[serde(default)]
    pub cookies: CookieMap,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub needs_relogin: bool,
    #[serde(default)]
    pub needs_binding: bool,
    #[serde(default)]
    pub params: HashMap<String, String>,
    pub added_at: String,
    pub cookies_updated_at: String,
    #[serde(default)]
    pub last_claim_date: Option<String>,
    #[serde(default)]
    pub last_claim_ok: bool,
    #[serde(default)]
    pub last_claim_msg: String,
}

fn default_true() -> bool {
    true
}

impl QQAccount {
    pub fn has_valid_cookie(&self) -> bool {
        self.cookies
            .get("skey")
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }
}

/// 发给前端的账号视图（不含 cookie 明文）
#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    pub id: String,
    pub uin: String,
    pub nickname: String,
    pub enabled: bool,
    pub needs_relogin: bool,
    pub needs_binding: bool,
    pub has_cookies: bool,
    pub cookie_names: Vec<String>,
    pub params: HashMap<String, String>,
    pub added_at: String,
    pub cookies_updated_at: String,
    pub last_claim_date: Option<String>,
    pub last_claim_ok: bool,
    pub last_claim_msg: String,
}

impl AccountView {
    pub fn from_account(a: &QQAccount) -> Self {
        let mut cookie_names: Vec<String> = a.cookies.keys().cloned().collect();
        cookie_names.sort();
        Self {
            id: a.id.clone(),
            uin: a.uin.clone(),
            nickname: a.nickname.clone(),
            enabled: a.enabled,
            needs_relogin: a.needs_relogin,
            needs_binding: a.needs_binding,
            has_cookies: a.has_valid_cookie(),
            cookie_names,
            params: a.params.clone(),
            added_at: a.added_at.clone(),
            cookies_updated_at: a.cookies_updated_at.clone(),
            last_claim_date: a.last_claim_date.clone(),
            last_claim_ok: a.last_claim_ok,
            last_claim_msg: a.last_claim_msg.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimRecord {
    pub id: String,
    pub account_id: String,
    pub uin: String,
    pub nickname: String,
    /// 本地日期 yyyy-mm-dd
    pub date: String,
    /// 本地时间 HH:mm:ss
    pub time: String,
    pub ok: bool,
    pub already: bool,
    pub message: String,
    /// manual | auto
    pub source: String,
}

/// 抓包桥回传的一次请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedRequest {
    pub method: String,
    pub url: String,
    pub body: String,
    pub t: u64,
}

/// 从抓包请求提炼出的请求模板
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestTemplate {
    pub flow_id: u32,
    pub method: String,
    /// 不含 query 的基础 URL
    pub url: String,
    /// query + body 合并后的参数（保持抓包顺序，用于展示/账号参数分析）
    pub params: Vec<(String, String)>,
    /// 原始完整 URL（含 query），回放时原样使用（sSDID 等会话参数必须在 query 上）
    #[serde(default)]
    pub raw_url: String,
    /// 原始完整 body，回放时只替换账号角色字段
    #[serde(default)]
    pub raw_body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityConfig {
    pub amesvr_url: String,
    pub referer: String,
    #[serde(default)]
    pub templates: HashMap<u32, RequestTemplate>,
    /// 角色绑定查询接口（comm.aci roleauth operation=query），自动学习参数用
    #[serde(default)]
    pub roleauth_query_url: Option<String>,
}

impl Default for ActivityConfig {
    fn default() -> Self {
        Self {
            amesvr_url: AMS_HOST.to_string(),
            referer: ACTIVITY_URL.to_string(),
            templates: HashMap::new(),
            roleauth_query_url: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimSettings {
    pub scheduler_enabled: bool,
    /// 每天 HH:mm 触发
    pub claim_time: String,
    pub min_gap_seconds: u64,
    pub max_gap_seconds: u64,
    pub notify_on_failure: bool,
    pub autostart: bool,
    /// 关闭主窗口时隐藏到托盘
    pub close_to_tray: bool,
    #[serde(default)]
    pub last_auto_run_date: String,
}

impl Default for ClaimSettings {
    fn default() -> Self {
        Self {
            scheduler_enabled: false,
            claim_time: "09:30".to_string(),
            min_gap_seconds: 30,
            max_gap_seconds: 120,
            notify_on_failure: true,
            autostart: false,
            close_to_tray: true,
            last_auto_run_date: String::new(),
        }
    }
}

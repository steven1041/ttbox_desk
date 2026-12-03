// 每日自动领钻石相关类型

export interface QQAccountView {
  id: string;
  uin: string;
  nickname: string;
  enabled: boolean;
  needs_relogin: boolean;
  needs_binding: boolean;
  has_cookies: boolean;
  cookie_names: string[];
  params: Record<string, string>;
  added_at: string;
  cookies_updated_at: string;
  last_claim_date: string | null;
  last_claim_ok: boolean;
  last_claim_msg: string;
}

export interface ClaimRecord {
  id: string;
  account_id: string;
  uin: string;
  nickname: string;
  date: string;
  time: string;
  ok: boolean;
  already: boolean;
  message: string;
  source: string;
}

export interface CapturedRequest {
  method: string;
  url: string;
  body: string;
  t: number;
}

export interface PageDiag {
  href: string;
  hooked: boolean;
  capsAll: number;
  perfTotal: number;
  perfAms: number;
  hosts: string[];
}

export interface FlushResult {
  captures: CapturedRequest[];
  diag: PageDiag | null;
}

export interface RequestTemplate {
  flow_id: number;
  method: string;
  url: string;
  params: [string, string][];
}

export interface ActivityConfig {
  amesvr_url: string;
  referer: string;
  templates: Record<string, RequestTemplate>;
}

export interface ClaimSettings {
  scheduler_enabled: boolean;
  claim_time: string;
  min_gap_seconds: number;
  max_gap_seconds: number;
  notify_on_failure: boolean;
  autostart: boolean;
  close_to_tray: boolean;
  last_auto_run_date: string;
}

export interface ClaimProgress {
  index: number;
  total: number;
  uin: string;
  nickname: string;
  ok: boolean;
  already: boolean;
  message: string;
}

export interface TemplateSummary {
  flow_id: number;
  activity_id: string;
  method: string;
  url: string;
  params: [string, string][];
}

export interface ValidityView {
  expired: boolean;
  i_ret: string;
  s_msg: string;
  learned_keys: string[];
}

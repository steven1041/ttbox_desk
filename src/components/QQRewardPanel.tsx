import React, { useEffect, useRef, useState } from "react";
import {
  CheckCircle,
  Clock,
  KeyRound,
  LogIn,
  Play,
  Plus,
  RefreshCw,
  Save,
  ShieldAlert,
  Trash2,
  X,
  Zap,
} from "lucide-react";
import { useQQReward } from "../hooks/useQQReward";
import { ClaimSettings, QQAccountView } from "../types/qq";
import { User } from "../types/auth";

interface QQRewardPanelProps {
  showToast: (
    message: string,
    type?: "info" | "success" | "warning" | "error",
  ) => void;
  user: User | null;
}

const todayStr = () => {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
};

/** 按日历日计算保存了几天：昨天保存的算 1 天（而不是满 24 小时才算） */
const cookieAgeDays = (iso: string): number => {
  try {
    const s = new Date(iso);
    const now = new Date();
    const startDay = new Date(s.getFullYear(), s.getMonth(), s.getDate()).getTime();
    const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    return Math.max(0, Math.round((today - startDay) / 86400000));
  } catch {
    return 0;
  }
};

/** MM-DD HH:mm */
const formatSavedAt = (iso: string): string => {
  try {
    const d = new Date(iso);
    const p = (n: number) => String(n).padStart(2, "0");
    return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  } catch {
    return iso;
  }
};

/** 百分号编码解码（部分字段是双重编码，反复解码直到无变化） */
const tryDecode = (s: string): string => {
  let cur = s;
  for (let i = 0; i < 3; i++) {
    if (!/%[0-9A-Fa-f]{2}/.test(cur)) break;
    try {
      const next = decodeURIComponent(cur);
      if (next === cur) break;
      cur = next;
    } catch {
      break;
    }
  }
  return cur;
};

type AccountStatus = "expired" | "binding" | "claimed" | "pending" | "disabled";

const statusOf = (a: QQAccountView): AccountStatus => {
  if (!a.enabled) return "disabled";
  if (a.needs_relogin || !a.has_cookies) return "expired";
  if (a.needs_binding) return "binding";
  if (a.last_claim_ok && a.last_claim_date === todayStr()) return "claimed";
  return "pending";
};

const STATUS_META: Record<
  AccountStatus,
  { label: string; cls: string }
> = {
  expired: { label: "需重新登录", cls: "bg-red-500/20 border-red-500/50 text-red-400" },
  binding: { label: "缺角色参数", cls: "bg-orange-500/20 border-orange-500/50 text-orange-400" },
  claimed: { label: "今日已领", cls: "bg-green-500/20 border-green-500/50 text-green-400" },
  pending: { label: "今日未领", cls: "bg-gray-500/20 border-gray-500/50 text-gray-400" },
  disabled: { label: "已停用", cls: "bg-gray-500/20 border-gray-500/50 text-gray-500" },
};

const QQRewardPanel: React.FC<QQRewardPanelProps> = ({ showToast, user }) => {
  const {
    accounts,
    records,
    settings,
    loginWindowOpen,
    claimRunning,
    progress,
    loginError,
    autoLearned,
    refreshAll,
    openLoginWindow,
    closeLoginWindow,
    checkValidity,
    claimOne,
    claimAll,
    deleteAccount,
    setAccountEnabled,
    saveSettings,
  } = useQQReward();

  const [busy, setBusy] = useState(false);
  const [settingsDraft, setSettingsDraft] = useState<ClaimSettings | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  useEffect(() => {
    if (settings) setSettingsDraft(settings);
  }, [settings]);

  // showToast 来自父组件，每次父组件重渲染（如 Toast 自动隐藏）都是新引用；
  // 用 ref 固定住，避免 effect 因依赖变化反复触发形成"提示不停弹"的死循环
  const showToastRef = useRef(showToast);
  showToastRef.current = showToast;

  // 后端登录错误（如非VIP绑定数超限）弹出提示
  useEffect(() => {
    if (loginError) showToastRef.current(loginError, "error");
  }, [loginError]);

  // 自动学习成功提示（用户在窗口里点领取后自动完成，无需手动操作）
  useEffect(() => {
    if (autoLearned)
      showToastRef.current(
        `已自动学习账号 ${autoLearned.uin} 的大区/角色参数，无需其他操作`,
        "success",
      );
  }, [autoLearned]);

  const withBusy = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await fn();
    } catch (err) {
      showToast(String(err).replace(/^"|"$/g, ""), "error");
    } finally {
      setBusy(false);
    }
  };

  const handleAddAccount = () =>
    withBusy(async () => {
      const maxAccounts = user?.is_vip ? Number.POSITIVE_INFINITY : 1;
      if (accounts.length >= maxAccounts) {
        showToast(
          "非VIP会员只能绑定 1 个QQ账号：升级VIP后无限制，或先删除现有账号再添加",
          "warning",
        );
        return;
      }
      await openLoginWindow(user?.is_vip ?? false);
      showToast("登录窗口已打开：请在窗口里点击“登录”并扫码", "info");
    });

  const handleClaimAll = () =>
    withBusy(async () => {
      if (accounts.filter((a) => a.enabled).length === 0) {
        showToast("还没有启用的账号，请先添加账号", "warning");
        return;
      }
      await claimAll("manual");
      showToast("已开始批量领取，进度会实时更新", "info");
    });

  const handleClaimOne = (a: QQAccountView) =>
    withBusy(async () => {
      const record = await claimOne(a.id);
      if (record.ok && !record.already) showToast(`${record.nickname}: ${record.message}`, "success");
      else if (record.already) showToast(`${record.nickname}: ${record.message}`, "info");
      else showToast(`${record.nickname}: ${record.message}`, "error");
    });

  const handleCheck = (a: QQAccountView) =>
    withBusy(async () => {
      const v = await checkValidity(a.id);
      if (v.expired) showToast(`${a.nickname}: 登录态已失效，请重新扫码`, "error");
      else
        showToast(
          `${a.nickname}: 登录态有效 ${v.learnedKeys.length ? `（学到参数: ${v.learnedKeys.join(", ")}）` : v.sMsg || ""}`,
          "success",
        );
    });

  const handleSaveSettings = () =>
    withBusy(async () => {
      if (!settingsDraft) return;
      await saveSettings(settingsDraft);
      showToast("设置已保存", "success");
    });

  return (
    <div className="space-y-8">
      {/* 标题 + 操作（吸顶，滚动后仍可添加账号/领取） */}
      <section className="sticky top-0 z-20 -mx-2 px-2 pt-2 pb-3 bg-background-dark/95 backdrop-blur-sm">
        <div className="flex items-center justify-between flex-wrap gap-3">
          <h2 className="text-2xl font-display text-primary">每日自动领钻石</h2>
          <div className="flex items-center gap-3 flex-wrap">
            <button
              className="flex items-center gap-2 bg-primary/20 hover:bg-primary/30 border border-primary/50 text-primary rounded-md px-4 py-2 text-sm transition-colors"
              onClick={handleAddAccount}
              disabled={busy}
            >
              <LogIn size={16} />
              添加账号（扫码登录）
            </button>
            <button
              className="flex items-center gap-2 bg-surface-dark border border-border-dark text-text-dark-primary rounded-md hover:bg-primary/20 hover:border-primary/70 px-4 py-2 text-sm transition-colors"
              onClick={handleClaimAll}
              disabled={busy || claimRunning}
            >
              <Zap size={16} className="text-primary" />
              {claimRunning ? "领取中..." : "立即领取全部"}
            </button>
            <button
              className="flex items-center gap-2 bg-surface-dark border border-border-dark text-text-dark-secondary rounded-md hover:text-text-dark-primary px-3 py-2 text-sm transition-colors"
              onClick={() => refreshAll()}
              disabled={busy}
            >
              <RefreshCw size={16} />
              刷新
            </button>
          </div>
        </div>

        {/* 登录窗口状态条 */}
        {loginWindowOpen && (
          <div className="flex items-center justify-between gap-3 p-3 bg-blue-500/10 border border-blue-500/30 rounded-lg mb-4">
            <span className="text-sm text-blue-300">
              登录窗口已打开：扫码登录后，在窗口页面里点一次“领取”按钮（首次会要求选择大区/角色），参数会自动学习，无需回主界面操作。
            </span>
            <button
              className="flex items-center gap-1 text-sm text-blue-300 hover:text-white border border-blue-500/40 rounded px-2 py-1"
              onClick={() => withBusy(closeLoginWindow)}
            >
              <X size={14} />
              关闭窗口
            </button>
          </div>
        )}

        {/* 批量领取进度 */}
        {claimRunning && progress && (
          <div className="p-3 bg-black/30 border border-border-dark rounded-lg mb-4">
            <div className="flex items-center gap-2 text-sm text-text-dark-primary mb-1">
              <Play size={14} className="text-primary" />
              正在领取 {progress.index}/{progress.total}：
              <span className="text-primary">{progress.nickname}</span>
            </div>
            <div className="text-xs text-text-dark-secondary">{progress.message}</div>
          </div>
        )}
      </section>

      {/* 账号列表 */}
      <section>
        <div className="flex items-center justify-between mb-4">
          <h3 className="text-xl font-display text-primary">账号（{accounts.length}）</h3>
          <button
            className="flex items-center gap-1 bg-primary/20 hover:bg-primary/30 border border-primary/50 text-primary rounded px-3 py-1 text-sm"
            onClick={handleAddAccount}
            disabled={busy}
          >
            <Plus size={14} />
            添加账号
          </button>
        </div>
        {accounts.length === 0 ? (
          <div className="p-6 bg-black/20 border border-border-dark rounded-lg text-sm text-text-dark-secondary space-y-1">
            <p>还没有账号。只需三步：</p>
            <p>1. 点击“添加账号”，在弹出的窗口里用 QQ 扫码登录；</p>
            <p>2. 在窗口页面里点一次“领取”按钮（首次会要求选择大区和角色）；</p>
            <p>3. 完成。参数自动学习，之后每天自动领取。</p>
          </div>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
            {accounts.map((a) => {
              const st = statusOf(a);
              const meta = STATUS_META[st];
              return (
                <div
                  key={a.id}
                  className="p-4 bg-surface-dark/60 border border-border-dark rounded-lg space-y-3"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="text-text-dark-primary font-semibold truncate">
                        {a.nickname}
                      </div>
                      <div className="text-xs text-text-dark-secondary">QQ {a.uin}</div>
                    </div>
                    <span className={`shrink-0 text-xs border rounded px-2 py-1 ${meta.cls}`}>
                      {meta.label}
                    </span>
                  </div>

                  <div className="text-xs text-text-dark-secondary space-y-1">
                    <div>
                      Cookie 保存于 {formatSavedAt(a.cookies_updated_at)}（已{" "}
                      {cookieAgeDays(a.cookies_updated_at)} 天，约 30 天过期）
                    </div>
                    {a.last_claim_date && (
                      <div>
                        上次领取: {a.last_claim_date} —{" "}
                        <span className={a.last_claim_ok ? "text-green-400" : "text-red-400"}>
                          {a.last_claim_msg || (a.last_claim_ok ? "成功" : "失败")}
                        </span>
                      </div>
                    )}
                    {Object.keys(a.params).length > 0 &&
                      (a.params.user_areaName ||
                      a.params.user_roleName ||
                      a.params.user_area ||
                      a.params.user_roleId ? (
                        <div>
                          大区/角色:{" "}
                          <span className="text-text-dark-primary">
                            {a.params.user_areaName
                              ? tryDecode(a.params.user_areaName)
                              : a.params.user_area || "?"}
                            {" · "}
                            {a.params.user_roleName
                              ? tryDecode(a.params.user_roleName)
                              : a.params.user_roleId || "?"}
                          </span>
                          {a.params.user_roleId && (
                            <span className="text-text-dark-secondary">
                              （ID {a.params.user_roleId}）
                            </span>
                          )}
                        </div>
                      ) : (
                        <div>角色参数: {Object.keys(a.params).length} 项</div>
                      ))}
                    {Object.keys(a.params).length === 0 && (
                      <div className="text-orange-400/80">
                        角色参数: 未配置（建议从 870282 模板应用参数）
                      </div>
                    )}
                  </div>

                    <div className="flex items-center gap-2 flex-wrap">
                      <button
                        className="flex items-center gap-1 bg-primary/20 hover:bg-primary/30 border border-primary/50 text-primary text-xs rounded px-2 py-1"
                        onClick={() => handleClaimOne(a)}
                        disabled={busy || claimRunning || st === "expired" || !a.enabled}
                      >
                        <Zap size={12} />
                        领取
                      </button>
                      <button
                        className="flex items-center gap-1 bg-black/30 border border-border-dark text-text-dark-secondary hover:text-text-dark-primary text-xs rounded px-2 py-1"
                        onClick={() => handleCheck(a)}
                        disabled={busy}
                      >
                        <ShieldAlert size={12} />
                        检测
                      </button>
                      {confirmDeleteId === a.id ? (
                        <>
                          <button
                            className="bg-red-600/80 hover:bg-red-600 text-white text-xs rounded px-2 py-1"
                            onClick={() =>
                              withBusy(async () => {
                                await deleteAccount(a.id);
                                setConfirmDeleteId(null);
                                showToast(`${a.nickname} 已删除`, "info");
                              })
                            }
                          >
                            确认删除
                          </button>
                          <button
                            className="text-text-dark-secondary text-xs hover:text-white px-2 py-1"
                            onClick={() => setConfirmDeleteId(null)}
                          >
                            取消
                          </button>
                        </>
                      ) : (
                        <button
                          className="flex items-center gap-1 bg-black/30 border border-border-dark text-red-400/80 hover:text-red-400 text-xs rounded px-2 py-1 ml-auto"
                          onClick={() => setConfirmDeleteId(a.id)}
                          disabled={busy}
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                      <label className="flex items-center gap-1 text-xs text-text-dark-secondary cursor-pointer">
                        <input
                          type="checkbox"
                          checked={a.enabled}
                          onChange={(e) =>
                            withBusy(() => setAccountEnabled(a.id, e.target.checked))
                          }
                        />
                        启用
                      </label>
                    </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* 定时设置 */}
      <section>
        <h3 className="text-xl font-display text-primary mb-4">
          <Clock size={18} className="inline mr-1" />
          自动领取设置
        </h3>
        {settingsDraft && (
          <div className="p-4 bg-surface-dark/60 border border-border-dark rounded-lg space-y-4">
            <div className="flex items-center gap-6 flex-wrap">
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                <input
                  type="checkbox"
                  checked={settingsDraft.scheduler_enabled}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, scheduler_enabled: e.target.checked })
                  }
                />
                启用每天定时领取
              </label>
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                触发时间
                <input
                  type="time"
                  className="bg-black/30 border border-border-dark rounded px-2 py-1 text-sm"
                  value={settingsDraft.claim_time}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, claim_time: e.target.value })
                  }
                />
              </label>
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                账号间隔
                <input
                  type="number"
                  min={1}
                  className="w-16 bg-black/30 border border-border-dark rounded px-2 py-1 text-sm"
                  value={settingsDraft.min_gap_seconds}
                  onChange={(e) =>
                    setSettingsDraft({
                      ...settingsDraft,
                      min_gap_seconds: Number(e.target.value) || 30,
                    })
                  }
                />
                ~
                <input
                  type="number"
                  min={1}
                  className="w-16 bg-black/30 border border-border-dark rounded px-2 py-1 text-sm"
                  value={settingsDraft.max_gap_seconds}
                  onChange={(e) =>
                    setSettingsDraft({
                      ...settingsDraft,
                      max_gap_seconds: Number(e.target.value) || 120,
                    })
                  }
                />
                秒（随机）
              </label>
            </div>
            <div className="flex items-center gap-6 flex-wrap">
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                <input
                  type="checkbox"
                  checked={settingsDraft.notify_on_failure}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, notify_on_failure: e.target.checked })
                  }
                />
                失败时系统通知
              </label>
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                <input
                  type="checkbox"
                  checked={settingsDraft.autostart}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, autostart: e.target.checked })
                  }
                />
                开机自动启动（需常驻后台）
              </label>
              <label className="flex items-center gap-2 text-sm text-text-dark-primary">
                <input
                  type="checkbox"
                  checked={settingsDraft.close_to_tray}
                  onChange={(e) =>
                    setSettingsDraft({ ...settingsDraft, close_to_tray: e.target.checked })
                  }
                />
                关闭窗口时最小化到托盘
              </label>
              <button
                className="flex items-center gap-2 bg-primary/20 hover:bg-primary/30 border border-primary/50 text-primary rounded px-4 py-1 text-sm"
                onClick={handleSaveSettings}
                disabled={busy}
              >
                <Save size={14} />
                保存设置
              </button>
            </div>
            <div className="text-xs text-text-dark-secondary">
              注意：定时领取要求应用处于运行状态（可以最小化到托盘）。关闭窗口后应用会留在托盘继续工作；要彻底退出请用托盘右键菜单的“退出”。
              {settingsDraft.last_auto_run_date && (
                <span> 上次自动执行: {settingsDraft.last_auto_run_date}</span>
              )}
            </div>
          </div>
        )}
      </section>

      {/* 领取记录 */}
      <section>
        <h3 className="text-xl font-display text-primary mb-4">领取记录（{records.length}）</h3>
        {records.length === 0 ? (
          <div className="p-4 bg-black/20 border border-border-dark rounded-lg text-sm text-text-dark-secondary">
            暂无领取记录
          </div>
        ) : (
          <div className="max-h-[360px] overflow-y-auto bg-surface-dark/40 border border-border-dark rounded-lg">
            <table className="w-full text-sm">
              <thead className="sticky top-0 z-10 bg-surface-dark">
                <tr className="text-left text-text-dark-secondary border-b border-border-dark">
                  <th className="px-3 py-2 font-medium">时间</th>
                  <th className="px-3 py-2 font-medium">账号</th>
                  <th className="px-3 py-2 font-medium">结果</th>
                  <th className="px-3 py-2 font-medium">信息</th>
                  <th className="px-3 py-2 font-medium">来源</th>
                </tr>
              </thead>
              <tbody>
                {records.map((r) => (
                  <tr key={r.id} className="border-b border-border-dark/50 last:border-0">
                    <td className="px-3 py-2 text-text-dark-secondary whitespace-nowrap">
                      {r.date} {r.time}
                    </td>
                    <td className="px-3 py-2 text-text-dark-primary whitespace-nowrap">
                      {r.nickname}
                    </td>
                    <td className="px-3 py-2 whitespace-nowrap">
                      <span className={r.already ? "text-gray-400" : "text-green-400"}>
                        {r.already ? "已领过" : "成功"}
                      </span>
                    </td>
                    <td className="px-3 py-2 text-text-dark-secondary">{r.message}</td>
                    <td className="px-3 py-2 text-text-dark-secondary whitespace-nowrap">
                      {r.source === "auto" ? "定时" : "手动"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

    </div>
  );
};

export default QQRewardPanel;

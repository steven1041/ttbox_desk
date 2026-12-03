import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  ClaimProgress,
  ClaimRecord,
  ClaimSettings,
  QQAccountView,
} from "../types/qq";

export const useQQReward = () => {
  const [accounts, setAccounts] = useState<QQAccountView[]>([]);
  const [records, setRecords] = useState<ClaimRecord[]>([]);
  const [settings, setSettings] = useState<ClaimSettings | null>(null);
  const [loginWindowOpen, setLoginWindowOpen] = useState(false);
  const [claimRunning, setClaimRunning] = useState(false);
  const [progress, setProgress] = useState<ClaimProgress | null>(null);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [autoLearned, setAutoLearned] = useState<{ uin: string; keys: string[] } | null>(null);
  const mountedRef = useRef(true);

  const refreshAccounts = useCallback(async () => {
    try {
      const list = await invoke<QQAccountView[]>("qq_list_accounts");
      if (mountedRef.current) setAccounts(list);
    } catch (err) {
      console.error("加载账号列表失败:", err);
    }
  }, []);

  const refreshRecords = useCallback(async () => {
    try {
      const list = await invoke<ClaimRecord[]>("qq_list_records", { limit: 100, onlyOk: true });
      if (mountedRef.current) setRecords(list);
    } catch (err) {
      console.error("加载领取记录失败:", err);
    }
  }, []);

  const refreshSettings = useCallback(async () => {
    try {
      const s = await invoke<ClaimSettings>("qq_get_settings");
      if (mountedRef.current) setSettings(s);
    } catch (err) {
      console.error("加载设置失败:", err);
    }
  }, []);

  const refreshAll = useCallback(async () => {
    await Promise.all([refreshAccounts(), refreshRecords(), refreshSettings()]);
  }, [refreshAccounts, refreshRecords, refreshSettings]);

  useEffect(() => {
    mountedRef.current = true;
    refreshAll();
    const unlisteners: UnlistenFn[] = [];

    const setup = async () => {
      unlisteners.push(
        await listen("qq-login-success", () => {
          refreshAccounts();
        }),
        await listen<{ message: string }>("qq-login-error", (e) => {
          if (mountedRef.current) setLoginError(e.payload.message);
        }),
        await listen<{ uin: string; keys: string[] }>("qq-params-autolearned", (e) => {
          if (!mountedRef.current) return;
          setAutoLearned(e.payload);
          refreshAccounts();
        }),
        await listen("qq-login-window-closed", () => {
          if (mountedRef.current) setLoginWindowOpen(false);
        }),
        await listen<ClaimProgress>("qq-claim-progress", (e) => {
          if (!mountedRef.current) return;
          setProgress(e.payload);
          refreshAccounts();
        }),
        await listen("qq-claim-done", () => {
          if (!mountedRef.current) return;
          setClaimRunning(false);
          refreshAccounts();
          refreshRecords();
        }),
        await listen("qq-auto-claim-started", () => {
          if (!mountedRef.current) return;
          setClaimRunning(true);
          refreshRecords();
        }),
      );
    };
    setup();

    return () => {
      mountedRef.current = false;
      unlisteners.forEach((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ---------- 操作 ----------

  const openLoginWindow = useCallback(async (isVip?: boolean) => {
    try {
      await invoke("qq_open_login_window", { isVip: isVip ?? null });
      if (mountedRef.current) setLoginWindowOpen(true);
      return true;
    } catch (err) {
      console.error("打开登录窗口失败:", err);
      throw err;
    }
  }, []);

  const closeLoginWindow = useCallback(async () => {
    try {
      await invoke("qq_close_login_window");
      if (mountedRef.current) setLoginWindowOpen(false);
    } catch (err) {
      console.error("关闭登录窗口失败:", err);
    }
  }, []);

  const checkValidity = useCallback(
    async (accountId: string): Promise<{ expired: boolean; sMsg: string; learnedKeys: string[] }> => {
      const v = await invoke<{ expired: boolean; s_msg: string; learned_keys: string[] }>(
        "qq_check_validity",
        { accountId },
      );
      await refreshAccounts();
      return { expired: v.expired, sMsg: v.s_msg, learnedKeys: v.learned_keys };
    },
    [refreshAccounts],
  );

  const claimOne = useCallback(
    async (accountId: string): Promise<ClaimRecord> => {
      const record = await invoke<ClaimRecord>("qq_claim_one", { accountId });
      await Promise.all([refreshAccounts(), refreshRecords()]);
      return record;
    },
    [refreshAccounts, refreshRecords],
  );

  const claimAll = useCallback(async (source?: string): Promise<boolean> => {
    const ok = await invoke<boolean>("qq_claim_all", { source: source ?? "manual" });
    if (ok && mountedRef.current) setClaimRunning(true);
    return ok;
  }, []);

  const deleteAccount = useCallback(
    async (accountId: string) => {
      await invoke("qq_delete_account", { id: accountId });
      await refreshAccounts();
    },
    [refreshAccounts],
  );

  const setAccountEnabled = useCallback(
    async (accountId: string, enabled: boolean) => {
      await invoke("qq_set_account_enabled", { id: accountId, enabled });
      await refreshAccounts();
    },
    [refreshAccounts],
  );

  const saveSettings = useCallback(
    async (s: ClaimSettings) => {
      await invoke("qq_save_settings", { settings: s });
      if (mountedRef.current) setSettings(s);
    },
    [],
  );

  return {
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
  };
};

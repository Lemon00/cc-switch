import type { AppId } from "@/lib/api/types";
import {
  checkEnvConflicts,
  ENV_CONFLICT_APP_IDS,
  flattenEnvConflicts,
  summarizeEnvCheckFailures,
  type EnvConflictCheckResult,
} from "@/lib/api/env";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

type EnvAppId = (typeof ENV_CONFLICT_APP_IDS)[number];
const CONFLICT_DISMISSED = "env_banner_dismissed";
const FAILURE_DISMISSED = "env_check_failure_dismissed";

function readDismissed(key: string): boolean {
  try {
    return Boolean(sessionStorage.getItem(key));
  } catch {
    return false;
  }
}

function storeDismissed(key: string, dismissed: boolean) {
  try {
    if (dismissed) sessionStorage.setItem(key, "true");
    else sessionStorage.removeItem(key);
  } catch {
    // Storage is optional; dismissal still applies to the current window.
  }
}

/** Keep only each application's latest check; IPC responses may arrive out of order. */
export function useEnvironmentConflicts(activeApp: AppId) {
  const [results, setResults] = useState<
    Record<string, EnvConflictCheckResult>
  >({});
  const [conflictDismissed, setConflictDismissed] = useState(() =>
    readDismissed(CONFLICT_DISMISSED),
  );
  const [failureDismissed, setFailureDismissed] = useState(() =>
    readDismissed(FAILURE_DISMISSED),
  );
  const mounted = useRef(false);
  const started = useRef(false);
  const versions = useRef<Record<EnvAppId, number>>({ claude: 0, codex: 0 });

  const checkApp = useCallback(async (app: EnvAppId) => {
    if (!mounted.current) return;
    const version = ++versions.current[app];
    let result: EnvConflictCheckResult;
    try {
      result = { ok: true, conflicts: await checkEnvConflicts(app) };
    } catch (error) {
      result = {
        ok: false,
        error: extractErrorMessage(error) || String(error),
      };
    }
    if (!mounted.current || version !== versions.current[app]) return;
    if (!result.ok) {
      console.error(
        "Failed to check environment conflicts:",
        app,
        result.error,
      );
    }
    setResults((previous) => ({ ...previous, [app]: result }));
  }, []);

  const checkAll = useCallback(async () => {
    await Promise.all(ENV_CONFLICT_APP_IDS.map(checkApp));
  }, [checkApp]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      started.current = false;
      // Invalidate even when React replays effects on the same hook instance.
      for (const app of ENV_CONFLICT_APP_IDS) ++versions.current[app];
    };
  }, []);

  useEffect(() => {
    if (!started.current) {
      started.current = true;
      void checkAll();
    } else {
      const app = ENV_CONFLICT_APP_IDS.find((app) => app === activeApp);
      if (app) void checkApp(app);
    }
  }, [activeApp, checkAll, checkApp]);

  const refreshEnvConflicts = useCallback(async () => {
    if (!mounted.current) return;
    // An explicit retry/deletion requests fresh notices, but a dismissal while
    // the check is pending must still win when that response arrives.
    setConflictDismissed(false);
    setFailureDismissed(false);
    storeDismissed(CONFLICT_DISMISSED, false);
    storeDismissed(FAILURE_DISMISSED, false);
    await checkAll();
  }, [checkAll]);

  const dismissEnvBanner = useCallback(() => {
    setConflictDismissed(true);
    storeDismissed(CONFLICT_DISMISSED, true);
  }, []);
  const dismissEnvCheckFailureBanner = useCallback(() => {
    setFailureDismissed(true);
    storeDismissed(FAILURE_DISMISSED, true);
  }, []);
  const envConflicts = useMemo(() => flattenEnvConflicts(results), [results]);
  const envCheckFailure = useMemo(
    () => summarizeEnvCheckFailures(results),
    [results],
  );

  return {
    envConflicts,
    envCheckFailure,
    showEnvBanner: !conflictDismissed && envConflicts.length > 0,
    showEnvCheckFailureBanner: !failureDismissed && envCheckFailure !== null,
    dismissEnvBanner,
    dismissEnvCheckFailureBanner,
    refreshEnvConflicts,
  };
}

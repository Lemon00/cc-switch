import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatRelativeTime } from "./format";

/** Keep the clock local to the labels so tables and charts do not redraw. */
function useSyncClock() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30000);
    return () => window.clearInterval(timer);
  }, []);
  return now;
}

export function UsageSyncLabel({
  lastSyncAt,
  syncing,
}: {
  lastSyncAt: number | null;
  syncing: boolean;
}) {
  const { t } = useTranslation();
  const now = useSyncClock();
  if (syncing) return <>{t("usage.syncStatus.syncing")}</>;
  if (lastSyncAt == null) return <>{t("usage.sessionSync.syncNow")}</>;
  const minutes = Math.max(0, Math.floor((now - lastSyncAt) / 60000));
  return (
    <>
      {minutes < 1
        ? t("usage.syncStatus.justNow")
        : t("usage.syncStatus.minutesAgo", { count: minutes })}
    </>
  );
}

export function UsageLastSynced({ lastSyncAt }: { lastSyncAt: number }) {
  const { t } = useTranslation();
  const now = useSyncClock();
  return (
    <>
      {t("usage.sources.lastSynced", {
        time: formatRelativeTime(lastSyncAt, t, now),
      })}
    </>
  );
}

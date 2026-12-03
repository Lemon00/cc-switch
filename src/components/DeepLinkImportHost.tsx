import { cleanupTauriListener } from "@/lib/tauriEventCleanup";
import { deeplinkApi } from "@/lib/api/deeplink";
import { listen } from "@/lib/api/desktopEvents";
import { lazy, Suspense, useEffect, useState } from "react";

const Dialog = lazy(() =>
  import("./DeepLinkImportDialog").then((m) => ({
    default: m.DeepLinkImportDialog,
  })),
);

export function DeepLinkImportHost() {
  const [active, setActive] = useState(false);
  useEffect(() => {
    let disposed = false;
    const activate = () => {
      if (!disposed) setActive(true);
    };
    const listener = listen("deeplink-pending", activate);
    const checkPending = () =>
      deeplinkApi
        .peekPendingDeeplink()
        .then((pending) => {
          if (pending) activate();
        })
        .catch((error) =>
          console.error("Failed to check pending deep link", error),
        );
    void listener.then(checkPending).catch(checkPending);
    return () => {
      disposed = true;
      void listener
        .then((off) => cleanupTauriListener(off, "deeplink-pending"))
        .catch(() => {});
    };
  }, []);
  return active ? (
    <Suspense fallback={null}>
      <Dialog />
    </Suspense>
  ) : null;
}

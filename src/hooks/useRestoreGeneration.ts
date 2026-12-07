import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { reliabilityApi } from "@/lib/api/reliability";
import { resetQueriesAfterRestore } from "@/lib/query/invalidation";

export function useRestoreGeneration() {
  const client = useQueryClient();
  useEffect(() => {
    let active = true;
    let generation: string | undefined;
    let pending = false;
    const refresh = async () => {
      if (pending) return;
      pending = true;
      try {
        const next = await reliabilityApi.generation();
        if (!active) return;
        if (generation !== undefined && next !== generation) {
          await reliabilityApi.refreshExternalRestore();
          if (!active) return;
          await resetQueriesAfterRestore(client);
        }
        generation = next;
      } catch {
      } finally {
        pending = false;
      }
    };
    void refresh();
    const timer = window.setInterval(() => void refresh(), 5000);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [client]);
}

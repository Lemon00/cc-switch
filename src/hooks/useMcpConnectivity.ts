import { MCP_APP_IDS } from "@/config/appCapabilities";
import { mcpApi } from "@/lib/api/mcp";
import type { McpServer, McpServersMap } from "@/types";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
export type McpConnectionState =
  | "unchecked"
  | "checking"
  | "connected"
  | "authRequired"
  | "disconnected";
type CheckResult = {
  /** The connection config the result was produced for. */
  config: string;
  state: McpConnectionState;
};
const isEnabled = (server: McpServer) =>
  MCP_APP_IDS.some((app) => server.apps[app]);
const configOf = (server: McpServer) => JSON.stringify(server.server);
/**
 * Page-local results, started only by the user: a check runs the configured
 * command (npx downloads, OAuth browser pops, containers), so opening the page
 * must not do it. No polling, focus refresh, retries, or persisted sessions.
 */
export function useMcpConnectivity(servers: McpServersMap | undefined) {
  const [results, setResults] = useState<Record<string, CheckResult>>({});
  // Result deliveries must not serialize every connection (including env/headers)
  // again. A server snapshot only changes when the catalog changes.
  const configsById = useMemo(
    () =>
      new Map(
        Object.entries(servers ?? {})
          .filter(([, server]) => isEnabled(server))
          .map(([id, server]) => [id, configOf(server)]),
      ),
    [servers],
  );
  // Only the latest request for a server may write its result.
  const generationRef = useRef(0);
  const latestRef = useRef(new Map<string, number>());
  // Config of each server's latest unfinished check.
  const runningRef = useRef(new Map<string, string>());
  const invalidatorsRef = useRef(new Map<string, () => void>());
  const cancelsRef = useRef(new Set<() => void>());
  const mountedRef = useRef(true);
  const cancelAll = useCallback(() => {
    for (const cancel of cancelsRef.current) cancel();
    cancelsRef.current.clear();
  }, []);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      cancelAll();
    };
  }, [cancelAll]);
  useEffect(() => {
    for (const [id, invalidate] of invalidatorsRef.current) {
      if (runningRef.current.get(id) !== configsById.get(id)) invalidate();
    }
    // Forget stale results permanently: A -> B -> A or delete -> recreate must
    // not resurrect a previous connection result or keep its credentials alive.
    setResults((previous) => {
      const kept = Object.entries(previous).filter(
        ([id, result]) => configsById.get(id) === result.config,
      );
      return kept.length === Object.keys(previous).length
        ? previous
        : Object.fromEntries(kept);
    });
  }, [configsById]);
  const check = useCallback(
    (ids: string[]) => {
      const configs: Record<string, string> = Object.create(null);
      for (const id of ids) {
        const config = configsById.get(id);
        if (config === undefined) continue;
        // The running check will answer for this config; don't probe it twice.
        if (runningRef.current.get(id) !== config) {
          invalidatorsRef.current.get(id)?.();
          configs[id] = config;
        }
      }
      const targets = Object.keys(configs);
      if (targets.length === 0) return;
      const generation = ++generationRef.current;
      for (const id of targets) {
        latestRef.current.set(id, generation);
        runningRef.current.set(id, configs[id]);
      }
      const pending = new Set(targets);
      const settle = (id: string, state: McpConnectionState) => {
        if (latestRef.current.get(id) !== generation) return;
        runningRef.current.delete(id);
        latestRef.current.delete(id);
        invalidatorsRef.current.delete(id);
        const config = configs[id];
        if (!mountedRef.current) return;
        setResults((previous) => ({
          ...previous,
          [id]: { config, state },
        }));
      };
      const checkingResults = Object.fromEntries(
        targets.map((id) => [
          id,
          { config: configs[id], state: "checking" as const },
        ]),
      );
      setResults((previous) => ({ ...previous, ...checkingResults }));
      let disposed = false;
      let hasDiscarded = false;
      const finish = () => cancelsRef.current.delete(cancel);
      const cancel = () => {
        if (disposed) return;
        disposed = true;
        // Their results will never arrive, and a replacing batch may skip them.
        pending.forEach((id) => {
          settle(id, "unchecked");
          delete configs[id];
        });
        pending.clear();
        finish();
        // Wait for registration even when cancelling wins the start-command race.
        void batch
          .then((id) => mcpApi.cancelConnectivityChecks(id))
          .catch(() => {});
      };
      for (const id of targets) {
        invalidatorsRef.current.set(id, () => {
          if (latestRef.current.get(id) !== generation) return;
          latestRef.current.delete(id);
          runningRef.current.delete(id);
          invalidatorsRef.current.delete(id);
          hasDiscarded = true;
          pending.delete(id);
          delete configs[id];
          // Keep other pending rows in a shared batch; release it as soon as
          // none of its results are useful anymore.
          if (pending.size === 0) cancel();
        });
      }
      cancelsRef.current.add(cancel);
      const batch = mcpApi.startConnectivityChecks(
        targets,
        ({ serverId, status }) => {
          if (disposed || !pending.delete(serverId)) return;
          settle(serverId, status === "failed" ? "disconnected" : status);
          delete configs[serverId];
          if (pending.size === 0) {
            if (hasDiscarded) cancel();
            else finish();
          }
        },
      );
      void batch.catch(() => {
        if (disposed) return;
        finish();
        pending.forEach((id) => {
          settle(id, "disconnected");
          delete configs[id];
        });
        pending.clear();
      });
    },
    [configsById],
  );
  /** Check every enabled server, replacing any checks still running. */
  const checkAll = useCallback(() => {
    cancelAll();
    check([...configsById.keys()]);
  }, [cancelAll, check, configsById]);
  const checkServer = useCallback((id: string) => check([id]), [check]);
  // Metadata, filtering and toggling another app keep a result; editing the
  // connection config makes it unchecked again. Disabled servers have no state.
  const states = useMemo(() => {
    const next: Record<string, McpConnectionState> = Object.create(null);
    for (const [id, config] of configsById) {
      const result = results[id];
      next[id] =
        result && result.config === config ? result.state : "unchecked";
    }
    return next;
  }, [configsById, results]);
  const checking = Object.values(states).includes("checking");
  const canCheck = Object.keys(states).length > 0;
  return { states, checking, canCheck, checkAll, checkServer };
}

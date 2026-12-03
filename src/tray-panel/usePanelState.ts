import { replaceEqualDeep } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import { trayPanelApi, type TrayPanelState } from "./api";
/** One read at a time; a change during a read requires a fresh snapshot. */
export function usePanelState() {
  const [state, setState] = useState<TrayPanelState | null>(null);
  const lastState = useRef<TrayPanelState | null>(null);
  const generation = useRef(0);
  const flight = useRef<Promise<void> | null>(null);
  const requested = useRef(0);
  const paused = useRef(false);
  useEffect(
    () => () => {
      generation.current++;
      flight.current = null;
    },
    [],
  );
  const load = useCallback(() => {
    paused.current = false;
    requested.current++;
    if (flight.current) return flight.current;
    const currentGeneration = generation.current;
    const run = async () => {
      let revision: number;
      do {
        revision = requested.current;
        try {
          const next = await trayPanelApi.state();
          if (currentGeneration !== generation.current || paused.current)
            return;
          // A notification arrived while reading. Do not flash the older snapshot.
          if (revision !== requested.current) continue;
          const snapshot = replaceEqualDeep(lastState.current, next);
          if (snapshot !== lastState.current) {
            lastState.current = snapshot;
            setState(snapshot);
          }
        } catch (error) {
          if (currentGeneration !== generation.current || paused.current)
            return;
          console.error("[TrayPanel] 读取托盘面板数据失败", error);
        }
      } while (revision !== requested.current);
    };
    flight.current = run().finally(() => {
      if (currentGeneration === generation.current) flight.current = null;
    });
    return flight.current;
  }, []);
  // Keep the in-flight slot until IPC settles so reopening cannot overlap reads.
  const pause = useCallback(() => {
    paused.current = true;
  }, []);
  const clearFeedback = useCallback(() => {
    const previous = lastState.current;
    if (!previous?.feedback) return;
    const next = { ...previous, feedback: null };
    lastState.current = next;
    setState(next);
  }, []);
  return { state, load, pause, clearFeedback, lastSnapshot: lastState };
}

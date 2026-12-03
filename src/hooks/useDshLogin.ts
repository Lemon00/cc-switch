import { dshApi, type DshLoginStart } from "@/lib/api/dsh";
import { deliverLoginLink } from "@/lib/authLoginLink";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLatestRef } from "./useLatestRef";

const POLL_INTERVAL_MS = 2000;
/**
 * 浏览器登录：后端起本机回调、向平台登记，这里打开授权页并轮询，直到登录写进共用的凭据文件。
 */
export function useDshLogin(onSignedIn: () => void) {
  const { t } = useTranslation();
  const signedInRef = useLatestRef(onSignedIn);
  const translateRef = useLatestRef(t);
  const [flow, setFlow] = useState<DshLoginStart | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const flowRef = useRef<DshLoginStart | null>(null);
  const generation = useRef(0);
  const start = useCallback(async () => {
    const currentGeneration = ++generation.current;
    const previous = flowRef.current;
    flowRef.current = null;
    setFlow(null);
    setError(null);
    setStarting(true);
    try {
      if (previous) await dshApi.loginCancel(previous.flowId);
      if (generation.current !== currentGeneration) return;
      const next = await dshApi.loginStart();
      if (generation.current !== currentGeneration) {
        void dshApi.loginCancel(next.flowId).catch(() => {});
        return;
      }
      flowRef.current = next;
      setFlow(next);
      void deliverLoginLink(next.authUrl, t);
    } catch (e) {
      if (generation.current !== currentGeneration) return;
      setFlow(null);
      setError(extractErrorMessage(e) || t("dsh.account.signInFailed"));
    } finally {
      if (generation.current === currentGeneration) setStarting(false);
    }
  }, [t]);
  const cancel = useCallback(() => {
    generation.current += 1;
    const current = flowRef.current;
    flowRef.current = null;
    if (current) void dshApi.loginCancel(current.flowId).catch(() => {});
    setFlow(null);
    setStarting(false);
    setError(null);
  }, []);
  useEffect(() => {
    if (!flow || error) return;
    let polling = false;
    const timer = window.setInterval(() => {
      if (polling || flowRef.current?.flowId !== flow.flowId) return;
      polling = true;
      dshApi
        .loginPoll(flow.flowId)
        .then((done) => {
          if (!done || flowRef.current?.flowId !== flow.flowId) return;
          flowRef.current = null;
          setFlow(null);
          toast.success(translateRef.current("dsh.account.signedIn"));
          signedInRef.current();
        })
        .catch((e) => {
          if (flowRef.current?.flowId !== flow.flowId) return;
          setError(
            extractErrorMessage(e) ||
              translateRef.current("dsh.account.signInFailed"),
          );
        })
        .finally(() => {
          polling = false;
        });
    }, POLL_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [flow, error, signedInRef, translateRef]);
  // 离开页面时撤下还在等的登录，本机回调端口随之关闭
  useEffect(
    () => () => {
      generation.current += 1;
      const current = flowRef.current;
      flowRef.current = null;
      if (current) void dshApi.loginCancel(current.flowId).catch(() => {});
    },
    [],
  );
  return {
    start,
    login: {
      starting,
      polling: Boolean(flow) && !error,
      pollingState: error
        ? ("error" as const)
        : flow
          ? ("polling" as const)
          : ("idle" as const),
      // 没有验证码：等待块只显示「在浏览器里继续」和打开授权页的按钮
      deviceCode: flow
        ? { user_code: "", verification_uri: flow.authUrl }
        : null,
      error,
      onCancel: cancel,
      onRetry: () => void start(),
    },
  };
}

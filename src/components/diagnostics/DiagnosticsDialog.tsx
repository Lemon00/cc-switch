import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { APP_CAPABILITIES, APP_LABELS } from "@/config/appCapabilities";
import type { AppId } from "@/lib/api";
import {
  reliabilityApi,
  type ConfigurationAction,
} from "@/lib/api/reliability";
import type { Provider } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { ConfigurationPlanDialog } from "./ConfigurationPlanDialog";
import { reliabilityText } from "@/lib/reliabilityText";

export function DiagnosticsDialog({
  app,
  open,
  onClose,
  providers,
  onNavigate,
}: {
  app: AppId;
  open: boolean;
  onClose: () => void;
  providers: Provider[];
  onNavigate: (
    target: "apps" | "providers" | "settings" | "backups" | "routing",
  ) => void;
}) {
  const { t } = useTranslation();
  const report = useQuery({
    queryKey: ["configuration-diagnostics", app],
    queryFn: () => reliabilityApi.diagnose(app),
    enabled: open,
    retry: false,
    staleTime: 0,
  });
  const [action, setAction] = useState<ConfigurationAction | null>(null);
  const [providerId, setProviderId] = useState("");
  const [exportMessage, setExportMessage] = useState("");
  const selected = providers.some((provider) => provider.id === providerId)
    ? providerId
    : (providers[0]?.id ?? "");
  const mounted = useRef(true);
  const exportId = useRef(0);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      exportId.current++;
    };
  }, [app]);
  const navigate = (
    target: "apps" | "providers" | "settings" | "backups" | "routing",
  ) => {
    onClose();
    onNavigate(target);
  };
  const copyReport = async () => {
    const requestId = ++exportId.current;
    try {
      const value = await reliabilityApi.exportReport(app);
      if (!mounted.current || exportId.current !== requestId) return;
      await navigator.clipboard.writeText(JSON.stringify(value, null, 2));
      if (mounted.current && exportId.current === requestId)
        setExportMessage(
          t("reliability.copied", { defaultValue: "已复制脱敏报告" }),
        );
    } catch (error) {
      if (mounted.current && exportId.current === requestId)
        setExportMessage(extractErrorMessage(error));
    }
  };
  return (
    <>
      <Dialog
        open={open}
        onOpenChange={(value) => {
          if (!value && !action) onClose();
        }}
      >
        <DialogContent className="max-w-2xl max-h-[85vh] overflow-y-auto">
          <DialogHeader>
            <DialogTitle>
              {APP_LABELS[app]} ·{" "}
              {t("reliability.diagnostics", { defaultValue: "配置诊断" })}
            </DialogTitle>
            <DialogDescription>
              {t("reliability.localOnly", {
                defaultValue:
                  "本地只读检查。按客户端、配置、路由和供应商定位问题；模型请求需在供应商测试中主动执行。",
              })}
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-wrap gap-2">
            <Button
              variant="outline"
              disabled={report.isFetching}
              onClick={() => void report.refetch()}
            >
              {t("common.retry", { defaultValue: "重新检测" })}
            </Button>
            <Button variant="outline" onClick={() => void copyReport()}>
              {t("reliability.copyReport", { defaultValue: "复制脱敏报告" })}
            </Button>
          </div>
          {exportMessage && (
            <p role="status" className="text-sm">
              {exportMessage}
            </p>
          )}
          {report.isPending && <p>{t("common.loading")}</p>}
          {report.isError && (
            <p role="alert">{extractErrorMessage(report.error)}</p>
          )}
          {report.data && (
            <div className="space-y-3">
              <p className="text-xs text-muted-foreground">
                {new Date(report.data.generatedAt).toLocaleString()}
              </p>
              {report.data.configPaths.map((path) => (
                <p key={path} className="break-all font-mono text-xs">
                  {path}
                </p>
              ))}
              {report.data.checks.map((check, index) => (
                <div
                  key={`${check.code}-${index}`}
                  className="rounded-md border p-3 text-sm"
                >
                  <p>
                    <strong>
                      {t(`reliability.check.${check.status}`, {
                        defaultValue: check.status,
                      })}
                    </strong>{" "}
                    · {reliabilityText(t, check.summary)}
                  </p>
                  <p className="text-xs text-muted-foreground">{check.code}</p>
                  {check.evidence.map((evidence, index) => (
                    <p key={index} className="break-all text-xs">
                      {reliabilityText(t, evidence)}
                    </p>
                  ))}
                  {check.actions.includes("manage_apps") && (
                    <Button variant="ghost" onClick={() => navigate("apps")}>
                      {t("reliability.manageApps", {
                        defaultValue: "检查客户端安装",
                      })}
                    </Button>
                  )}
                  {check.actions.includes("open_config") && (
                    <Button
                      variant="ghost"
                      onClick={() => navigate("settings")}
                    >
                      {t("reliability.reviewConfig", {
                        defaultValue: "检查配置目录",
                      })}
                    </Button>
                  )}
                  {check.actions.includes("recover_operation") && (
                    <Button
                      variant="ghost"
                      onClick={() => setAction({ kind: "recover", app })}
                    >
                      {t("reliability.recover", {
                        defaultValue: "预览恢复操作",
                      })}
                    </Button>
                  )}
                  {check.actions.includes("preview_direct") && (
                    <Button
                      variant="ghost"
                      onClick={() =>
                        setAction({
                          kind: "mode",
                          app,
                          target: "direct",
                          providerId: null,
                        })
                      }
                    >
                      {t("reliability.previewMode.direct", {
                        defaultValue: "预览切回直连",
                      })}
                    </Button>
                  )}
                  {check.actions.some((action) =>
                    ["review_routing", "start_proxy", "apply_mode"].includes(
                      action,
                    ),
                  ) && (
                    <Button variant="ghost" onClick={() => navigate("routing")}>
                      {t("reliability.reviewRouting", {
                        defaultValue: "检查路由设置",
                      })}
                    </Button>
                  )}
                  {check.actions.some((action) =>
                    ["choose_provider", "test_provider"].includes(action),
                  ) && (
                    <Button
                      variant="ghost"
                      onClick={() => navigate("providers")}
                    >
                      {t("reliability.chooseProvider", {
                        defaultValue: "管理供应商",
                      })}
                    </Button>
                  )}
                  {check.actions.includes("restore_backup") && (
                    <Button variant="ghost" onClick={() => navigate("backups")}>
                      {t("reliability.backups", { defaultValue: "备份与恢复" })}
                    </Button>
                  )}
                </div>
              ))}
            </div>
          )}
          <div className="space-y-3 border-t pt-3">
            <p className="text-sm">
              {t("reliability.guide", {
                defaultValue:
                  "首次配置：确认安装与目录 → 添加供应商 → 预览并应用 → 在供应商测试中验证模型。",
              })}
            </p>
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" onClick={() => navigate("providers")}>
                {t("reliability.chooseProvider", {
                  defaultValue: "管理供应商",
                })}
              </Button>
              <Button variant="outline" onClick={() => navigate("backups")}>
                {t("reliability.backups", { defaultValue: "备份与恢复" })}
              </Button>
            </div>
            {providers.length > 0 && (
              <label className="block text-sm">
                {t("reliability.targetProvider", {
                  defaultValue: "目标供应商",
                })}
                <select
                  aria-label={t("reliability.targetProvider", {
                    defaultValue: "目标供应商",
                  })}
                  value={selected}
                  onChange={(event) => setProviderId(event.target.value)}
                  className="ml-2 rounded border bg-background p-2"
                >
                  {providers.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <div className="flex flex-wrap gap-2">
              {app !== "agy" && (
                <Button
                  disabled={!selected}
                  onClick={() =>
                    setAction({ kind: "provider", app, providerId: selected })
                  }
                >
                  {t("reliability.previewProvider", {
                    defaultValue: "预览应用供应商",
                  })}
                </Button>
              )}
              {APP_CAPABILITIES[app].mode && (
                <>
                  {(["direct", "route", "aggregation"] as const).map(
                    (target) => (
                      <Button
                        key={target}
                        variant="outline"
                        disabled={target !== "direct" && !selected}
                        onClick={() =>
                          setAction({
                            kind: "mode",
                            app,
                            target,
                            providerId: target === "direct" ? null : selected,
                          })
                        }
                      >
                        {t(`reliability.previewMode.${target}`, {
                          defaultValue: `预览 ${target}`,
                        })}
                      </Button>
                    ),
                  )}
                </>
              )}
            </div>
          </div>
        </DialogContent>
      </Dialog>
      <ConfigurationPlanDialog
        action={action}
        onClose={() => setAction(null)}
        onApplied={() => void report.refetch()}
      />
    </>
  );
}

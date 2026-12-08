import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  reliabilityApi,
  type ConfigurationAction,
  type ConfigurationPlan,
  type OperationReport,
} from "@/lib/api/reliability";
import { resetQueriesAfterRestore } from "@/lib/query/invalidation";
import { extractErrorMessage } from "@/utils/errorUtils";
import { reliabilityText } from "@/lib/reliabilityText";

export function OperationResult({ report }: { report: OperationReport }) {
  const { t } = useTranslation();
  return (
    <div role="status" className="space-y-2 text-sm">
      <p>
        {t(`reliability.result.${report.status}`, {
          defaultValue: report.status,
        })}
      </p>
      {report.safetyBackup && (
        <p>
          {t("reliability.safetyBackup", { defaultValue: "恢复前备份" })}:{" "}
          {report.safetyBackup}
        </p>
      )}
      <ul>
        {report.steps.map((step, index) => (
          <li key={index}>
            {t(`reliability.resource.${step.resource}`, {
              defaultValue: step.resource,
            })}
            :{" "}
            {t(`reliability.step.${step.status}`, {
              defaultValue: step.status,
            })}
            {step.detail ? ` — ${step.detail}` : ""}
          </li>
        ))}
      </ul>
      {report.recoveryAvailable && (
        <p>
          {t("reliability.recoveryAvailable", {
            defaultValue: "存在未完成的操作，可在配置诊断中预览并恢复。",
          })}
        </p>
      )}
    </div>
  );
}

export function ConfigurationPlanDialog({
  action,
  onClose,
  onApplied,
}: {
  action: ConfigurationAction | null;
  onClose: () => void;
  onApplied?: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [plan, setPlan] = useState<ConfigurationPlan | null>(null);
  const [error, setError] = useState("");
  const [report, setReport] = useState<OperationReport | null>(null);
  const [busy, setBusy] = useState(false);
  const [retry, setRetry] = useState(0);
  const identity = JSON.stringify(action);
  const current = useRef(identity);
  const submitting = useRef(false);
  const generation = useRef(0);
  const mounted = useRef(true);
  current.current = identity;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    let active = true;
    generation.current++;
    setPlan(null);
    setError("");
    setReport(null);
    if (action)
      void reliabilityApi
        .preview(action)
        .then((value) => {
          if (active) setPlan(value);
        })
        .catch((error) => {
          if (active) setError(extractErrorMessage(error));
        });
    return () => {
      active = false;
    };
  }, [identity, retry]);
  const apply = async () => {
    if (!plan || submitting.current) return;
    submitting.current = true;
    const requestGeneration = generation.current;
    setBusy(true);
    setError("");
    try {
      const result = await reliabilityApi.apply(plan);
      if (
        mounted.current &&
        current.current === identity &&
        generation.current === requestGeneration
      ) {
        setReport(result);
        setPlan(null);
      }
      await resetQueriesAfterRestore(client);
      if (
        !mounted.current ||
        current.current !== identity ||
        generation.current !== requestGeneration
      )
        return;
      if (result.status === "succeeded") onApplied?.();
    } catch (error) {
      if (
        mounted.current &&
        current.current === identity &&
        generation.current === requestGeneration
      ) {
        setError(extractErrorMessage(error));
        setPlan(null);
      }
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  return (
    <Dialog
      open={action !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent
        zIndex="alert"
        className="max-w-xl max-h-[85vh] overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>
            {t("reliability.preview", { defaultValue: "配置变更预览" })}
          </DialogTitle>
          <DialogDescription>
            {t("reliability.previewHint", {
              defaultValue:
                "核对受影响文件和字段后提交。配置变化时需要重新预览。",
            })}
          </DialogDescription>
        </DialogHeader>
        {plan && (
          <div className="space-y-3 text-sm">
            <ul>
              {plan.files.map((file) => (
                <li key={file} className="break-all font-mono">
                  {file}
                </li>
              ))}
            </ul>
            <p>
              {plan.fields
                .map((field) => reliabilityText(t, field))
                .join(" · ")}
            </p>
            <ul>
              {plan.effects.map((effect, index) => (
                <li key={index}>{reliabilityText(t, effect)}</li>
              ))}
            </ul>
          </div>
        )}
        {!plan && !error && !report && <p>{t("common.loading")}</p>}
        {error && <p role="alert">{error}</p>}
        {report && <OperationResult report={report} />}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>
            {t("common.close", { defaultValue: "关闭" })}
          </Button>
          {(error || (report && report.status !== "succeeded")) && (
            <Button
              disabled={busy}
              onClick={() => setRetry((value) => value + 1)}
            >
              {t("reliability.previewAgain", { defaultValue: "重新预览" })}
            </Button>
          )}
          {plan && (
            <Button disabled={busy} onClick={() => void apply()}>
              {t("reliability.apply", { defaultValue: "确认应用" })}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

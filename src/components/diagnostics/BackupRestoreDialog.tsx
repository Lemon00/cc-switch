import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { reliabilityApi, type OperationReport } from "@/lib/api/reliability";
import { resetQueriesAfterRestore } from "@/lib/query/invalidation";
import { extractErrorMessage } from "@/utils/errorUtils";
import { OperationResult } from "./ConfigurationPlanDialog";
import { reliabilityText } from "@/lib/reliabilityText";

export function BackupRestoreDialog({
  filename,
  onClose,
}: {
  filename: string | null;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const preview = useQuery({
    queryKey: ["backup-restore-preview", filename],
    queryFn: () => reliabilityApi.previewRestore(filename!),
    enabled: filename !== null,
    retry: false,
    gcTime: 0,
    staleTime: 0,
  });
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<OperationReport | null>(null);
  const [error, setError] = useState("");
  const current = useRef(filename);
  const submitting = useRef(false);
  const generation = useRef(0);
  const mounted = useRef(true);
  current.current = filename;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    generation.current++;
    setReport(null);
    setError("");
  }, [filename]);
  const restore = async () => {
    if (!preview.data || submitting.current || preview.isFetching || error)
      return;
    submitting.current = true;
    const requestGeneration = generation.current;
    setBusy(true);
    setError("");
    try {
      const value = await reliabilityApi.restore(preview.data);
      if (
        mounted.current &&
        current.current === filename &&
        generation.current === requestGeneration
      )
        setReport(value);
      await resetQueriesAfterRestore(client);
    } catch (error) {
      if (
        mounted.current &&
        current.current === filename &&
        generation.current === requestGeneration
      )
        setError(extractErrorMessage(error));
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  return (
    <Dialog
      open={filename !== null}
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
            {t("reliability.restorePreview", { defaultValue: "备份恢复预览" })}
          </DialogTitle>
          <DialogDescription>{filename}</DialogDescription>
        </DialogHeader>
        {preview.isFetching && !report && <p>{t("common.loading")}</p>}
        {preview.error && (
          <p role="alert">{extractErrorMessage(preview.error)}</p>
        )}
        {preview.data && !report && (
          <div className="space-y-2 text-sm">
            <p>
              {t("reliability.restoreCounts", {
                defaultValue:
                  "供应商 {{providers}} · MCP {{mcpServers}} · 提示词 {{prompts}}",
                ...preview.data.backup,
              })}
            </p>
            <ul>
              {preview.data.effects.map((effect, index) => (
                <li key={index}>{reliabilityText(t, effect)}</li>
              ))}
            </ul>
          </div>
        )}
        {error && <p role="alert">{error}</p>}
        {report && <OperationResult report={report} />}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={onClose}>
            {t("common.close", { defaultValue: "关闭" })}
          </Button>
          {(preview.isError ||
            (report && report.status !== "succeeded") ||
            error) && (
            <Button
              disabled={busy}
              onClick={() => {
                setReport(null);
                setError("");
                void preview.refetch();
              }}
            >
              {t("reliability.previewAgain", { defaultValue: "重新预览" })}
            </Button>
          )}
          {!report && (
            <Button
              disabled={
                busy ||
                !preview.data ||
                preview.isFetching ||
                preview.isError ||
                !!error
              }
              onClick={() => void restore()}
            >
              {t("reliability.restore", { defaultValue: "确认恢复" })}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

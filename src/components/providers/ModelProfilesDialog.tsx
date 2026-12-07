import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { modelProfilesApi } from "@/lib/api/modelProfiles";
import type { AppId } from "@/lib/api";
import { fetchModelsDev } from "@/lib/modelsDev";
import { invalidateQueriesAfterChange } from "@/lib/query/invalidation";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetDescription,
} from "@/components/ui/sheet";
import { extractErrorMessage } from "@/utils/errorUtils";

export function ModelProfilesDialog({
  app,
  providerId,
  onClose,
}: {
  app: AppId;
  providerId: string;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const key = ["modelProfiles", app, providerId];
  const query = useQuery({
    queryKey: key,
    queryFn: () => modelProfilesApi.get(app, providerId),
  });
  const refresh = async () => {
    await invalidateQueriesAfterChange(client, { queryKey: key });
    await invalidateQueriesAfterChange(client, {
      queryKey: ["providers", app],
    });
  };
  const apply = useMutation({
    mutationFn: (revision: string) =>
      modelProfilesApi.apply(app, providerId, revision),
    onSuccess: refresh,
  });
  const verify = useMutation({
    mutationFn: (model: string) =>
      modelProfilesApi.verify(app, providerId, model),
    onSuccess: refresh,
  });
  const catalog = useMutation({
    mutationFn: fetchModelsDev,
    onSuccess: refresh,
  });
  const busy = apply.isPending || verify.isPending || catalog.isPending;
  const error = query.error ?? apply.error ?? verify.error ?? catalog.error;
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent width={620} closeLabel={t("common.close")}>
        <SheetHeader>
          <SheetTitle>{t("modelProfiles.title")}</SheetTitle>
          <SheetDescription>{t("modelProfiles.description")}</SheetDescription>
        </SheetHeader>
        <SheetBody className="space-y-4">
          <div className="flex gap-2">
            <Button disabled={busy} onClick={() => catalog.mutate()}>
              {t("modelProfiles.refreshCatalog")}
            </Button>
            {["codex", "opencode", "dsh"].includes(app) && (
              <Button
                disabled={busy || !query.data}
                onClick={() => query.data && apply.mutate(query.data.revision)}
              >
                {t("modelProfiles.apply")}
              </Button>
            )}
          </div>
          <p className="text-caption text-fg-2">
            {t("modelProfiles.applyHelp")}
          </p>
          <p className="text-caption">
            {t("modelProfiles.catalogTime")}:{" "}
            {query.data?.catalogUpdatedAt
              ? new Date(query.data.catalogUpdatedAt * 1000).toLocaleString()
              : t("modelProfiles.unknown")}
          </p>
          {error && (
            <div role="alert">
              {extractErrorMessage(error)}{" "}
              <Button
                onClick={() => {
                  apply.reset();
                  verify.reset();
                  catalog.reset();
                  void query.refetch();
                }}
              >
                {t("common.retry")}
              </Button>
            </div>
          )}
          {query.isPending && <p role="status">{t("common.loading")}</p>}
          {query.data?.models.length === 0 && (
            <p>{t("modelProfiles.noModels")}</p>
          )}
          {query.data?.models.map((model) => (
            <section
              key={model.model}
              className="space-y-2 rounded-panel border border-border p-3"
            >
              <p className="font-semibold">{model.displayName}</p>
              <p className="font-mono text-caption">
                {model.model} · {model.protocol}
              </p>
              <table className="w-full text-left text-caption">
                <thead>
                  <tr>
                    <th>{t("modelProfiles.field")}</th>
                    <th>{t("modelProfiles.value")}</th>
                    <th>{t("modelProfiles.source")}</th>
                  </tr>
                </thead>
                <tbody>
                  {model.evidence.map((e, index) => (
                    <tr key={index}>
                      <td>{t(`modelProfiles.${e.field}`)}</td>
                      <td className="max-w-56 break-words">
                        {JSON.stringify(e.value)}
                      </td>
                      <td>
                        {t(`modelProfiles.${e.source}`, {
                          defaultValue: e.source,
                        })}
                        {e.stale && ` · ${t("modelProfiles.stale")}`}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {model.limitations.map((limit) => (
                <p key={limit} className="text-caption text-fg-2">
                  {t(`modelProfiles.${limit}`)}
                </p>
              ))}
              <p className="text-caption">
                {model.verification
                  ? `${model.verification.success ? t("modelProfiles.passed") : t("modelProfiles.failed")} · ${new Date(model.verification.testedAt * 1000).toLocaleString()} · ${model.verification.scope} · ${model.verification.protocol}${model.verification.current ? "" : ` · ${t("modelProfiles.stale")}`}`
                  : t("modelProfiles.unverified")}
              </p>
              {model.verification && (
                <p className="text-caption">{model.verification.detail}</p>
              )}
              {query.data?.textVerificationAvailable && (
                <>
                  <p className="text-caption text-fg-2">
                    {t("modelProfiles.billable")}
                  </p>
                  <Button
                    disabled={busy}
                    onClick={() => verify.mutate(model.model)}
                  >
                    {t("modelProfiles.verify")}
                  </Button>
                </>
              )}
            </section>
          ))}
          {verify.data && (
            <p role="status">
              {verify.data.detail}
              {!verify.data.current && ` · ${t("modelProfiles.stale")}`}
            </p>
          )}
        </SheetBody>
      </SheetContent>
    </Sheet>
  );
}

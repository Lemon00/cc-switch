import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { routingApi, type RoutingPolicy } from "@/lib/api/routing";
import type { StackAppId } from "@/config/appCapabilities";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useProvidersQuery } from "@/lib/query/queries";
import { extractErrorMessage } from "@/utils/errorUtils";
import { supportsFailover } from "@/utils/providerCapabilities";

export function RoutingPolicyFields({ app }: { app: StackAppId }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const key = ["aggregationPolicy", app];
  const query = useQuery({ queryKey: key, queryFn: () => routingApi.get(app) });
  const providers = useProvidersQuery(app);
  const mutation = useMutation({
    mutationFn: (policy: RoutingPolicy) => routingApi.save(app, policy),
    onSuccess: () => client.invalidateQueries({ queryKey: key }),
  });
  const policy = query.data;
  if (!policy)
    return (
      <div role="status">
        {query.isError ? extractErrorMessage(query.error) : t("common.loading")}{" "}
        {query.isError && (
          <Button onClick={() => void query.refetch()}>
            {t("common.retry")}
          </Button>
        )}
      </div>
    );
  const save = (patch: Partial<RoutingPolicy>) =>
    mutation.mutate({
      ...policy,
      priority: providers.data
        ? policy.priority.filter((id) => accounts.some((p) => p.id === id))
        : policy.priority,
      ...patch,
    });
  const accounts = Object.values(providers.data?.providers ?? {}).filter((p) =>
    supportsFailover(app, p),
  );
  const order = [
    ...policy.priority.filter((id) => accounts.some((p) => p.id === id)),
    ...accounts.map((p) => p.id).filter((id) => !policy.priority.includes(id)),
  ];
  const move = (index: number, delta: number) => {
    const next = [...order];
    [next[index], next[index + delta]] = [next[index + delta], next[index]];
    save({ priority: next.filter((id) => accounts.some((p) => p.id === id)) });
  };
  return (
    <div className="space-y-3">
      <label className="text-caption font-semibold">
        {t("routing.strategy")}
      </label>
      <Select
        value={policy.strategy}
        disabled={mutation.isPending}
        onValueChange={(strategy: RoutingPolicy["strategy"]) =>
          save({ strategy })
        }
      >
        <SelectTrigger aria-label={t("routing.strategy")}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="round_robin">
            {t("routing.round_robin")}
          </SelectItem>
          <SelectItem value="priority">{t("routing.priority")}</SelectItem>
        </SelectContent>
      </Select>
      <label className="flex items-center justify-between text-body">
        {t("routing.affinity")}
        <Switch
          checked={policy.sessionAffinity}
          disabled={mutation.isPending}
          onCheckedChange={(sessionAffinity) => save({ sessionAffinity })}
        />
      </label>
      <p className="text-caption text-fg-2">{t("routing.help")}</p>
      {policy.strategy === "priority" && (
        <ol className="space-y-1">
          {order
            .filter((id) => accounts.some((p) => p.id === id))
            .map((id) => {
              const index = order.indexOf(id);
              return (
                <li key={id} className="flex items-center gap-2 text-caption">
                  <span className="flex-1">
                    {accounts.find((p) => p.id === id)?.name}
                  </span>
                  <Button
                    variant="quiet"
                    size="sm"
                    disabled={mutation.isPending || index === 0}
                    onClick={() => move(index, -1)}
                    aria-label={`${t("routing.up")} ${id}`}
                  >
                    ↑
                  </Button>
                  <Button
                    variant="quiet"
                    size="sm"
                    disabled={mutation.isPending || index === order.length - 1}
                    onClick={() => move(index, 1)}
                    aria-label={`${t("routing.down")} ${id}`}
                  >
                    ↓
                  </Button>
                </li>
              );
            })}
        </ol>
      )}
      {mutation.isError && (
        <p role="alert" className="text-danger-text">
          {extractErrorMessage(mutation.error)}{" "}
          <Button
            onClick={() => {
              mutation.reset();
              void query.refetch();
            }}
          >
            {t("common.retry")}
          </Button>
        </p>
      )}
    </div>
  );
}

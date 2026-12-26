import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useProviderStats } from "@/lib/query/usage";
import { cn } from "@/lib/utils";
import type { UsageRangeSelection } from "@/types/usage";
import { useCallback } from "react";
import type { ProviderStats } from "@/types/usage";
import { useStatsSort } from "./statsSort";
import { useTranslation } from "react-i18next";
import {
  fmtInt,
  formatTokensCompact,
  getLocaleFromLanguage,
  getResolvedLang,
} from "./format";
import { getUsageProviderLabel, usageProviderTitle } from "./providerLabel";
import {
  PerformanceCells,
  PerformanceHeaders,
  SortableHeader,
} from "./statsColumns";
import { TablePagination, useClientPagination } from "./TablePagination";
import { usageTable } from "./usageTable";
interface ProviderStatsTableProps {
  range: UsageRangeSelection;
  appType?: string;
  providerName?: string;
  model?: string;
  refreshIntervalMs: number;
}
export function ProviderStatsTable({
  range,
  appType,
  providerName,
  model,
  refreshIntervalMs,
}: ProviderStatsTableProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTitle } = useMoneyFormat();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const { data: stats, isLoading } = useProviderStats(
    range,
    { appType, providerName, model },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );
  // 画板：默认按请求数排序（后端按成本排）；点表头换列、再点反过来。名称按界面上显示的标签排
  const getName = useCallback(
    (stat: ProviderStats) =>
      getUsageProviderLabel(stat.providerName, t, stat.providerId).label,
    [t],
  );
  const { sort, rows, onSort } = useStatsSort(stats, getName);
  const pagination = useClientPagination(
    rows,
    JSON.stringify([range, appType, providerName, model, sort]),
  );
  if (isLoading) {
    return <div className={usageTable.skeleton} />;
  }
  return (
    <div className="flex flex-col">
      <div className={usageTable.scroller}>
        {/* 和请求日志同一套列组与取宽：按内容取宽、至少铺满面板，放不下横向滚动 */}
        <table
          className={cn(usageTable.table, "w-max min-w-full")}
          aria-label={t("usage.providerStats")}
        >
          <thead>
            <tr className={usageTable.headRow}>
              <SortableHeader sort={sort} onSort={onSort} sortKey="name">
                {t("usage.provider")}
              </SortableHeader>
              <SortableHeader sort={sort} onSort={onSort} sortKey="requests">
                {t("usage.requests")}
              </SortableHeader>
              <SortableHeader
                sort={sort}
                onSort={onSort}
                sortKey="cost"
                className={usageTable.groupGap}
              >
                {t("usage.cost")}
              </SortableHeader>
              <SortableHeader
                sort={sort}
                onSort={onSort}
                sortKey="tokens"
                className={usageTable.groupGap}
              >
                {t("usage.tokens")}
              </SortableHeader>
              <PerformanceHeaders sort={sort} onSort={onSort} />
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <tr>
                <td colSpan={7} className={usageTable.empty}>
                  {t("usage.noData")}
                </td>
              </tr>
            ) : (
              pagination.pageRows.map((stat) => {
                const provider = getUsageProviderLabel(
                  stat.providerName,
                  t,
                  stat.providerId,
                );
                return (
                  <tr
                    key={JSON.stringify([stat.appType, stat.providerId])}
                    className={usageTable.row}
                  >
                    <td className={usageTable.td}>
                      <span title={usageProviderTitle(provider)}>
                        {provider.label}
                      </span>
                    </td>
                    <td className={usageTable.td}>
                      {fmtInt(stat.requestCount, locale)}
                    </td>
                    <td
                      className={cn(
                        usageTable.td,
                        usageTable.groupGap,
                        "font-medium",
                      )}
                      title={moneyTitle(stat.totalCost, 6)}
                    >
                      {money(stat.totalCost, 2)}
                    </td>
                    <td
                      className={cn(usageTable.td, usageTable.groupGap)}
                      title={fmtInt(stat.totalTokens, locale)}
                    >
                      {formatTokensCompact(stat.totalTokens, locale)}
                    </td>
                    <PerformanceCells stat={stat} />
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
      <TablePagination
        page={pagination.page}
        totalPages={pagination.totalPages}
        total={pagination.total}
        onPageChange={pagination.setPage}
      />
    </div>
  );
}

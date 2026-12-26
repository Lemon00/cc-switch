import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import type { AppMode } from "@/types/proxy";
import {
  isOfficialAccount,
  providerNeedsRouting,
  supportsFailover,
  supportsOfficialProxyTakeover,
} from "@/utils/providerCapabilities";
import type { TFunction } from "i18next";
/**
 * 供应商卡片怎么画（v7）：当前那张的模式色、状态文字或按钮、徽标。由列表按应用和正在查看的
 * 模式算好交给卡片，卡片本身不再判断模式。
 */
export type CardTone = "direct" | "route" | "stack";
export type ChipTone =
  | "outline"
  | "direct"
  | "route"
  | "stack"
  | "success"
  | "warning"
  | "danger";
export interface CardChip {
  key: string;
  label: string;
  tone: ChipTone;
  title?: string;
}
export interface CardMenuOption {
  key: string;
  label: string;
  detail?: string;
  onSelect: () => void;
}
/** 「更多」菜单里跟当前模式有关的一项。 */
export interface CardMenuItem {
  key: string;
  label: string;
  /** 不能点的原因：照常列出来，原因写在名字下面 */
  disabledReason?: string;
  onSelect: () => void;
  submenu?: {
    title: string;
    options: CardMenuOption[];
  };
}
export interface CardButton {
  key: string;
  label: string;
  onClick: () => void;
  /** 不能点的原因：按钮照常画出来，原因挂在按钮的说明卡上 */
  disabledReason?: string;
}
export interface CardPresentation {
  tone?: CardTone;
  /** 主操作位换成状态文字（使用中 / 路由中 / 当前默认 / 已添加…） */
  status?: {
    label: string;
    dot: CardTone | "muted";
  };
  buttons: CardButton[];
  menuItems?: CardMenuItem[];
  chips: CardChip[];
  dim?: boolean;
  /** 故障转移队列里的上移 / 下移（键盘也能排序） */
  move?: {
    onUp?: () => void;
    onDown?: () => void;
  };
  /** 在队列里且路由服务在跑时显示健康状态 */
  showHealth?: boolean;
  editDisabledReason?: string;
  deleteDisabledReason?: string;
}
export interface ProviderSection {
  key: string;
  title?: string;
  help?: {
    title: string;
    body: string;
  };
  /** 标题后面一句常驻的灰字说明（DSH：Web 和 Desktop 共用这份列表） */
  note?: string;
  emptyText?: string;
  items: {
    provider: Provider;
    presentation: CardPresentation;
  }[];
}
function agyCustomCa(app: AppId, provider: Provider): boolean {
  const settings = provider.settingsConfig as {
    gateway?: { caCertPath?: unknown };
  };
  const path = settings?.gateway?.caCertPath;
  return app === "agy" && typeof path === "string" && path.trim() !== "";
}
export function blockedFromRouting(app: AppId, provider: Provider): boolean {
  return (
    ((app === "agy" || app === "opencode") &&
      !supportsFailover(app, provider)) ||
    (isOfficialAccount(app, provider) &&
      !supportsOfficialProxyTakeover(app, provider))
  );
}
/**
 * 故障转移队列里把一家上移 / 下移一格后，各家要写回的 sortIndex。队列顺序就是供应商的排序：
 * 按队列成员原来占着的位置重新分配。位置必须两两不同，否则换位后并列、顺序看起来没动——
 * 两家 sortIndex 相同，或新加的供应商没有 sortIndex、拿下标兜底时撞上别家的值，都会这样。
 * 移不动（不在队列 / 已到头）返回 null。
 */
export function queueMoveSortUpdates(
  items: {
    providerId: string;
    sortIndex?: number;
  }[],
  providers: Record<string, Pick<Provider, "sortIndex">>,
  providerId: string,
  delta: -1 | 1,
):
  | {
      id: string;
      sortIndex: number;
    }[]
  | null {
  const index = items.findIndex((item) => item.providerId === providerId);
  const target = index + delta;
  if (index < 0 || target < 0 || target >= items.length) return null;
  const order = items.map((item) => item.providerId);
  order.splice(index, 1);
  order.splice(target, 0, providerId);
  const slots = items
    .map(
      (item, i) => item.sortIndex ?? providers[item.providerId]?.sortIndex ?? i,
    )
    .sort((a, b) => a - b);
  for (let i = 1; i < slots.length; i++) {
    if (slots[i] <= slots[i - 1]) slots[i] = slots[i - 1] + 1;
  }
  return order.map((id, i) => ({ id, sortIndex: slots[i] }));
}
export interface SwitchModeInput {
  app: AppId;
  t: TFunction;
  providers: Provider[];
  active: AppMode;
  view: AppMode;
  directId: string | null;
  routeId: string | null;
  failoverOn: boolean;
  /** 队列里的 id，按优先级 */
  queue: string[];
  /** 聚合名单（含默认那家）：id → 发布的模型数 */
  stackMembers: Map<string, number>;
  /** 需要路由的原因（悬停「需要路由」时的说明） */
  routingReason: (provider: Provider) => string;
  serviceRunning: boolean;
  actions: {
    switchDirect: (provider: Provider) => void;
    needsRouteDialog: (provider: Provider) => void;
    exitAndUse: (provider: Provider) => void;
    routeTo: (provider: Provider) => void;
    queueAdd: (provider: Provider) => void;
    queueRemove: (provider: Provider) => void;
    queueMove: (provider: Provider, delta: -1 | 1) => void;
    stackAdd: (provider: Provider) => void;
    stackRemove: (provider: Provider) => void;
    stackSetDefault: (provider: Provider) => void;
  };
}
export function buildSwitchSections(input: SwitchModeInput): ProviderSection[] {
  const { t, active, directId, routeId } = input;
  // 后端 is_referenced：直连指针指着的、路由 / 聚合模式下正在路由的，都删不掉。
  // 不管当前看的是哪个视图都要标出来，否则确认后后端拒绝、确认框还卡在原地
  // 路由 / 聚合时直连那家不算「正在用」，路由页卡上也不标，单独说明为什么删不掉
  const deleteBlockedReason = (id: string) => {
    if (active !== "direct" && id === routeId)
      return t("providerCard.reason.inUseCannotDelete");
    if (id === directId)
      return active === "direct"
        ? t("providerCard.reason.inUseCannotDelete")
        : t("providerCard.reason.directDefaultCannotDelete");
    return undefined;
  };
  return buildSwitchSectionsByView(input).map((section) => ({
    ...section,
    items: section.items.map((item) => {
      const reason = deleteBlockedReason(item.provider.id);
      return reason
        ? {
            ...item,
            presentation: {
              ...item.presentation,
              deleteDisabledReason: reason,
            },
          }
        : item;
    }),
  }));
}
function buildSwitchSectionsByView(input: SwitchModeInput): ProviderSection[] {
  const {
    app,
    t,
    providers,
    active,
    view,
    directId,
    routeId,
    failoverOn,
    queue,
    stackMembers,
    actions,
  } = input;
  // 早期绑定托管账号的 Codex 官方卡没有 category，按身份认
  const official = (p: Provider) => isOfficialAccount(app, p);
  const chip = {
    official: (): CardChip => ({
      key: "official",
      label: t("providerCard.chip.official"),
      tone: "outline",
    }),
    needsRoute: (p: Provider): CardChip => ({
      key: "needsRoute",
      label: t("providerCard.chip.needsRoute"),
      tone: "outline",
      title: input.routingReason(p),
    }),
    // 只在直连页上标：不用点开「回到直连」的确认框，在列表里就看得出会落到哪家。
    // 路由页上没有跟直连那家有关的操作，不标
    directWhenDirect: (): CardChip => ({
      key: "direct",
      label: t("providerCard.chip.directWhenDirect"),
      tone: "direct",
      title: t("provider.directProviderHint"),
    }),
  };
  const base = (p: Provider) => {
    const chips: CardChip[] = [];
    if (official(p)) chips.push(chip.official());
    if (providerNeedsRouting(app, p)) chips.push(chip.needsRoute(p));
    return chips;
  };
  const officialOnly = (p: Provider) => (official(p) ? [chip.official()] : []);
  const blockedChip = (provider: Provider): CardChip | undefined => {
    if (official(provider)) return;
    if (app === "opencode") {
      return {
        key: "opencodeProxy",
        label: t("providerCard.chip.opencodeProxy"),
        tone: "outline",
        title: t("providerCard.reason.opencodeProxy"),
      };
    }
    if (app !== "agy") return;
    if (agyCustomCa(app, provider)) {
      return {
        key: "customCa",
        label: "CA",
        tone: "outline",
        title: t("providerCard.reason.agyCa"),
      };
    }
    if (!supportsFailover(app, provider)) {
      return {
        key: "invalidGateway",
        label: t("providerCard.chip.invalidGateway"),
        tone: "outline",
        title: t("providerCard.reason.invalidGateway"),
      };
    }
  };
  const blocked = (p: Provider, label: string, reason: string) => ({
    provider: p,
    presentation: {
      chips: officialOnly(p),
      dim: true,
      buttons: [
        {
          key: "blocked",
          label,
          onClick: () => undefined,
          disabledReason: blockedChip(p)?.title ?? reason,
        },
      ],
    } satisfies CardPresentation,
  });
  if (view === "direct") {
    return [
      {
        key: "all",
        items: providers.map((p) => {
          const chips = base(p);
          if (active === "direct") {
            if (p.id === directId) {
              return {
                provider: p,
                presentation: {
                  tone: "direct",
                  status: {
                    label: t("providerCard.status.inUse"),
                    dot: "direct",
                  },
                  chips,
                  buttons: [],
                },
              };
            }
            return {
              provider: p,
              presentation: {
                chips,
                buttons: [
                  {
                    key: "switch",
                    label: t("providerCard.action.switch"),
                    onClick: () =>
                      providerNeedsRouting(app, p)
                        ? actions.needsRouteDialog(p)
                        : actions.switchDirect(p),
                  },
                ],
              },
            };
          }
          // 实际在路由 / 聚合，正在查看直连
          if (p.id === directId) chips.push(chip.directWhenDirect());
          return {
            provider: p,
            presentation: {
              chips,
              buttons: [
                {
                  key: "exitAndUse",
                  label: t("providerCard.action.backToDirectAndUse"),
                  onClick: () => actions.exitAndUse(p),
                  disabledReason: providerNeedsRouting(app, p)
                    ? t("providerCard.reason.needsRoute", {
                        reason: input.routingReason(p),
                      })
                    : undefined,
                },
              ],
            },
          };
        }),
      },
    ];
  }
  if (view === "route") {
    const noRoute = t("providerCard.reason.noRoute");
    if (active === "route" && !failoverOn) {
      return [
        {
          key: "all",
          items: providers.map((p) => {
            if (blockedFromRouting(app, p))
              return blocked(p, t("providerCard.action.routeHere"), noRoute);
            const chips = officialOnly(p);
            if (p.id === routeId) {
              return {
                provider: p,
                presentation: {
                  tone: "route",
                  status: {
                    label: t("providerCard.status.routing"),
                    dot: "route",
                  },
                  chips,
                  buttons: [],
                },
              };
            }
            return {
              provider: p,
              presentation: {
                chips,
                buttons: [
                  {
                    key: "routeHere",
                    label: t("providerCard.action.routeHere"),
                    onClick: () => actions.routeTo(p),
                  },
                ],
              },
            };
          }),
        },
      ];
    }
    if (active === "route") {
      // 故障转移开着：队列 + 不在队列。P 序号和上下移按完整队列算，`providers`
      // 可能被搜索过滤过、只决定画哪些卡；「路由中」是后端记下的那家（转移成功后
      // 会换），不一定是队首
      const byId = new Map(providers.map((p) => [p.id, p]));
      const routing =
        routeId !== null && queue.includes(routeId) ? routeId : queue[0];
      const queueItems = queue.flatMap((id, index) => {
        const p = byId.get(id);
        if (!p) return [];
        const current = id === routing;
        return [
          {
            provider: p,
            presentation: {
              tone: current ? "route" : undefined,
              status: current
                ? {
                    label: t("providerCard.status.routing"),
                    dot: "route" as const,
                  }
                : undefined,
              chips: [
                {
                  key: "priority",
                  label: `P${index + 1}`,
                  tone: "outline" as const,
                },
              ],
              showHealth: input.serviceRunning,
              buttons: [
                {
                  key: "queueRemove",
                  label: t("providerCard.action.removeFromQueue"),
                  onClick: () => actions.queueRemove(p),
                },
              ],
              move: {
                onUp: index > 0 ? () => actions.queueMove(p, -1) : undefined,
                onDown:
                  index < queue.length - 1
                    ? () => actions.queueMove(p, 1)
                    : undefined,
              },
            } satisfies CardPresentation,
          },
        ];
      });
      const rest = providers
        .filter((p) => !queue.includes(p.id))
        .map((p) => {
          if (blockedFromRouting(app, p))
            return blocked(p, t("providerCard.action.addToQueue"), noRoute);
          // Codex 官方账号卡能路由，但后端不让它进队列（靠客户端自己的登录，不能和别家轮换）
          if (!supportsFailover(app, p))
            return blocked(
              p,
              t("providerCard.action.addToQueue"),
              t("providerCard.reason.noFailover"),
            );
          return {
            provider: p,
            presentation: {
              chips: officialOnly(p),
              buttons: [
                {
                  key: "queueAdd",
                  label: t("providerCard.action.addToQueue"),
                  onClick: () => actions.queueAdd(p),
                },
              ],
            } satisfies CardPresentation,
          };
        });
      return [
        {
          key: "queue",
          title: t("providerCard.section.queue", { count: queueItems.length }),
          help: {
            title: t("providerCard.section.queueHelpTitle"),
            body: t("providerCard.section.queueHelp"),
          },
          emptyText: t("providerCard.section.queueEmpty"),
          items: queueItems,
        },
        {
          key: "rest",
          title: t("providerCard.section.notInQueue", { count: rest.length }),
          items: rest,
        },
      ];
    }
    // 实际在直连 / 聚合，正在查看路由：行上没有主操作，要生效只有通知条的「开始路由」，
    // 路由到哪家在确认框里选（预选上次那家，框里看得到，卡上不再标）。不能路由的官方订阅
    // 没有按钮可挂原因，原因挂在「官方」徽标上
    return [
      {
        key: "all",
        items: providers.map((p) => {
          if (blockedFromRouting(app, p))
            return {
              provider: p,
              presentation: {
                chips: [
                  blockedChip(p) ?? { ...chip.official(), title: noRoute },
                ],
                dim: true,
                buttons: [],
              } satisfies CardPresentation,
            };
          return {
            provider: p,
            presentation: {
              chips: officialOnly(p),
              buttons: [],
            } satisfies CardPresentation,
          };
        }),
      },
    ];
  }
  // view === "stack"
  const on = active === "stack";
  const defaultId = (() => {
    const candidate = on ? routeId : (routeId ?? directId);
    const p = providers.find((x) => x.id === candidate);
    return p && !blockedFromRouting(app, p) ? p.id : null;
  })();
  const defaultProvider = providers.find((p) => p.id === defaultId);
  // 行上的主操作只有名单的添加 / 移除；「设为默认」在「更多」菜单里：进了聚合当场生效，
  // 在直连时只记下选择（切换时的确认框里还能改）。正在路由时不能点：默认和路由目标是同一个
  // 指针，改了就是当场换路由
  const setDefaultItems = (p: Provider): CardMenuItem[] => [
    {
      key: "setDefault",
      label: t("providerCard.action.setDefault"),
      disabledReason:
        active === "route"
          ? t("providerCard.reason.defaultWhileRouting")
          : undefined,
      onSelect: () => actions.stackSetDefault(p),
    },
  ];
  const memberIds = providers
    .filter((p) => p.id !== defaultId && stackMembers.has(p.id))
    .map((p) => p.id);
  const modelsChip = (p: Provider): CardChip => {
    const count = stackMembers.get(p.id) ?? 0;
    return count > 0
      ? {
          key: "models",
          label: t("providerCard.chip.models", { count }),
          tone: "outline",
        }
      : {
          key: "models",
          label: t("providerCard.chip.noModels"),
          tone: "warning",
          title: t("provider.stackBadgeNoModels"),
        };
  };
  const defaultItems = defaultProvider
    ? [
        {
          provider: defaultProvider,
          presentation: {
            tone: on ? ("stack" as const) : undefined,
            status: on
              ? {
                  label: t("providerCard.status.currentDefault"),
                  dot: "stack" as const,
                }
              : {
                  label: t("providerCard.status.defaultAfterSwitch"),
                  dot: "muted" as const,
                },
            chips: [
              {
                key: "default",
                label: t("providerCard.chip.default"),
                tone: on ? ("outline" as const) : ("stack" as const),
              },
              ...officialOnly(defaultProvider),
            ],
            buttons: [],
          } satisfies CardPresentation,
        },
      ]
    : [];
  const memberItems = memberIds.map((id) => {
    const p = providers.find((x) => x.id === id)!;
    return {
      provider: p,
      presentation: {
        chips: [modelsChip(p)],
        menuItems: setDefaultItems(p),
        buttons: [
          {
            key: "remove",
            label: t("providerCard.action.remove"),
            onClick: () => actions.stackRemove(p),
          },
        ],
      } satisfies CardPresentation,
    };
  });
  const availItems = providers
    .filter((p) => p.id !== defaultId && !memberIds.includes(p.id))
    .map((p) => {
      if (blockedFromRouting(app, p)) {
        return blocked(
          p,
          t("providerCard.action.add"),
          t("providerCard.reason.noStack"),
        );
      }
      if (official(p)) {
        return {
          provider: p,
          presentation: {
            chips: [chip.official()],
            menuItems: setDefaultItems(p),
            buttons: [
              {
                key: "add",
                label: t("providerCard.action.add"),
                onClick: () => undefined,
                disabledReason: t("providerCard.reason.officialStack"),
              },
            ],
          } satisfies CardPresentation,
        };
      }
      return {
        provider: p,
        presentation: {
          chips: providerNeedsRouting(app, p) ? [chip.needsRoute(p)] : [],
          // 还没添加的也能直接设为默认：后端会把默认那家一起加进名单
          menuItems: setDefaultItems(p),
          buttons: [
            {
              key: "add",
              label: t("providerCard.action.add"),
              onClick: () => actions.stackAdd(p),
            },
          ],
        } satisfies CardPresentation,
      };
    });
  return [
    {
      key: "default",
      title: on
        ? t("providerCard.section.stackDefault")
        : t("providerCard.section.stackDefaultAfterSwitch"),
      help: {
        title: t("providerCard.section.stackDefault"),
        body: t("providerCard.section.stackDefaultHelp"),
      },
      emptyText: t("providerCard.section.stackNoDefault"),
      items: defaultItems,
    },
    {
      key: "members",
      title: t("providerCard.section.added", { count: memberItems.length }),
      emptyText: t("providerCard.section.stackEmpty"),
      items: memberItems,
    },
    {
      key: "available",
      title: t("providerCard.section.available", { count: availItems.length }),
      items: availItems,
    },
  ];
}
// ─── 启动器式应用（Antigravity）──────────────────────────────────────────────
export interface LaunchInput {
  app: AppId;
  t: TFunction;
  providers: Provider[];
  openTerminal: (provider: Provider) => void;
}
export function buildLaunchSections(input: LaunchInput): ProviderSection[] {
  const { app, t, providers, openTerminal } = input;
  return [
    {
      key: "all",
      items: providers.map((p) => ({
        provider: p,
        presentation: {
          chips: isOfficialAccount(app, p)
            ? [
                {
                  key: "official",
                  label: t("providerCard.chip.official"),
                  tone: "outline",
                },
              ]
            : [],
          buttons: [
            {
              key: "openTerminal",
              label: t("provider.openTerminalWithProvider"),
              onClick: () => openTerminal(p),
            },
          ],
        },
      })),
    },
  ];
}
export interface AdditiveInput {
  app: AppId;
  t: TFunction;
  providers: Provider[];
  isInConfig: (provider: Provider) => boolean;
  /** OpenCode：当前启用的 OMO / OMO Slim */
  currentOmoId?: string | null;
  currentOmoSlimId?: string | null;
  defaultModel?: {
    providerId: string;
    model: string;
  } | null;
  /** OpenCode：每家可选的模型 */
  defaultModelOptions?: (provider: Provider) => {
    id: string;
    name?: string;
  }[];
  /** 「已添加」里列表外另画的卡（DSH 的 DeepSeek 账号卡），计入标题数字 */
  extraAdded?: number;
  actions: {
    add: (provider: Provider) => void;
    remove: (provider: Provider) => void;
    disableOmo: (provider: Provider) => void;
    setDefault: (provider: Provider, modelId?: string) => void;
  };
}
export function buildAdditiveSections(input: AdditiveInput): ProviderSection[] {
  const { app, t, providers, actions } = input;
  const added: ProviderSection["items"] = [];
  const available: ProviderSection["items"] = [];

  for (const p of providers) {
    const chips: CardChip[] = [];

    const isOmo = p.category === "omo";
    const isOmoSlim = p.category === "omo-slim";
    if (isOmo) chips.push({ key: "omo", label: "OMO", tone: "outline" });
    if (isOmoSlim) chips.push({ key: "slim", label: "Slim", tone: "outline" });

    // OMO / Slim：插件配置，同一时间只启用一个
    if (isOmo || isOmoSlim) {
      const enabled = isOmo
        ? p.id === input.currentOmoId
        : p.id === input.currentOmoSlimId;
      if (enabled) {
        // 分组标题已经写了「已添加」，按钮是「停用」，卡上不再重复写状态
        added.push({
          provider: p,
          presentation: {
            chips,
            buttons: [
              {
                key: "disable",
                label: t("providerCard.action.disable"),
                onClick: () => actions.disableOmo(p),
              },
            ],
          },
        });
      } else {
        available.push({
          provider: p,
          presentation: {
            chips,
            buttons: [
              {
                key: "enable",
                label: t("providerCard.action.enable"),
                onClick: () => actions.add(p),
              },
            ],
          },
        });
      }
      continue;
    }

    if (!input.isInConfig(p)) {
      available.push({
        provider: p,
        presentation: {
          chips,
          buttons: [
            {
              key: "add",
              label: t("providerCard.action.add"),
              onClick: () => actions.add(p),
            },
          ],
        },
      });
      continue;
    }

    // 已添加：白底、不写「● 已添加」（分组标题和「移除」已经说清楚）；蓝底只给默认那一家
    const buttons: CardButton[] = [];
    const menuItems: CardMenuItem[] = [];
    let status: CardPresentation["status"];
    let isDefault = false;
    // OpenCode 的顶层 model 允许移走所指的那家。
    if (app === "opencode") {
      isDefault = input.defaultModel?.providerId === p.id;
      if (isDefault) {
        status = { label: t("providerCard.status.default"), dot: "direct" };
        chips.push({
          key: "defaultModel",
          label: t("providerCard.chip.defaultModel", {
            model: input.defaultModel?.model ?? "",
          }),
          tone: "outline",
        });
      } else {
        const models = input.defaultModelOptions?.(p) ?? [];
        // 「设为默认」放「更多」菜单，不占卡片上的主操作位；多个模型时展开子菜单选。
        // OpenCode 内置供应商可以不列模型（运行时才有），给不出选项就不显示
        if (models.length > 0) {
          menuItems.push({
            key: "setDefault",
            label: t("providerCard.action.setDefault"),
            onSelect: () => actions.setDefault(p, models[0]?.id),
            submenu:
              models.length > 1
                ? {
                    title: t("providerCard.action.setDefault"),
                    options: models.map((model) => ({
                      key: model.id,
                      label: model.name?.trim() || model.id,
                      detail:
                        model.name?.trim() && model.name.trim() !== model.id
                          ? model.id
                          : undefined,
                      onSelect: () => actions.setDefault(p, model.id),
                    })),
                  }
                : undefined,
          });
        }
      }
    }

    buttons.push({
      key: "remove",
      label: t("providerCard.action.remove"),
      onClick: () => actions.remove(p),
    });

    added.push({
      provider: p,
      presentation: {
        tone: isDefault ? "direct" : undefined,
        status,
        chips,
        buttons,
        menuItems: menuItems.length ? menuItems : undefined,
      },
    });
  }

  return [
    {
      key: "added",
      title: t("providerCard.section.added", {
        count: added.length + (input.extraAdded ?? 0),
      }),
      help: {
        title: t("providerCard.section.addedHelpTitle"),
        // DSH 的供应商一起写进 Web 和 Desktop 两份配置，在这里说明
        body:
          app === "dsh"
            ? t("dsh.sharedProviders")
            : t("providerCard.section.addedHelp", {
                app: t(`apps.${app}`),
              }),
      },
      note: app === "dsh" ? t("dsh.sharedProvidersNote") : undefined,
      emptyText: t("providerCard.section.addedEmpty"),
      items: added,
    },
    {
      key: "available",
      title: t("providerCard.section.available", { count: available.length }),
      items: available,
    },
  ];
}

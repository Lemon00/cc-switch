import {
  useEditProviderRequest,
  type EditProviderStore,
} from "@/components/providers/editProviderStore";
import type { AppId } from "@/lib/api";
import type { ProviderEditorSave } from "@/lib/api/providers";
import type { Provider } from "@/types";
import { lazy, useCallback } from "react";
const EditProviderDialog = lazy(() =>
  import("@/components/providers/EditProviderDialog").then((m) => ({
    default: m.EditProviderDialog,
  })),
);
interface EditProviderHostProps {
  store: EditProviderStore;
  appId: AppId;
  onSubmit: (payload: {
    provider: Provider;
    originalId?: string;
    editorSave?: ProviderEditorSave;
    expectedProvider?: Provider;
  }) => Promise<void> | void;
  isProxyTakeover: boolean;
  currentProviderId: string;
}
/**
 * 编辑页的宿主：只有它订阅「正在编辑哪个供应商」，打开、关闭编辑页时 App 和列表不重渲染。
 * 面板默认无退出动画，关闭即卸载，释放供应商快照与编辑状态。
 */
export function EditProviderHost({
  store,
  appId,
  onSubmit,
  isProxyTakeover,
  currentProviderId,
}: EditProviderHostProps) {
  const request = useEditProviderRequest(store);
  const handleOpenChange = useCallback(
    (open: boolean) => {
      if (!open) store.close();
    },
    [store],
  );
  if (!request) return null;
  return (
    <EditProviderDialog
      open
      provider={request.provider}
      onOpenChange={handleOpenChange}
      onSubmit={onSubmit}
      appId={appId}
      isProxyTakeover={isProxyTakeover}
      isCurrent={request.provider.id === currentProviderId}
      modeView={request.modeView}
    />
  );
}

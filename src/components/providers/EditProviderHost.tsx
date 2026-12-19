import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import type { AppId, AuthCenterTarget } from "@/lib/api";
import { useLastValidValue } from "@/hooks/useLastValidValue";
import { useProviderActions } from "@/hooks/useProviderActions";
import { preloadOnIdle } from "@/lib/preloadOnIdle";
import { EditorContext } from "@/lib/unsavedChanges";
import type {
  EditProviderRequest,
  EditProviderStore,
} from "./editProviderStore";

const loadEdit = () => import("./EditProviderDialog");
const loadAdd = () => import("./AddProviderDialog");
const EditProviderDialog = lazy(() =>
  loadEdit().then((m) => ({ default: m.EditProviderDialog })),
);
const AddProviderDialog = lazy(() =>
  loadAdd().then((m) => ({ default: m.AddProviderDialog })),
);

interface EditProviderHostProps {
  store: EditProviderStore;
  appId: AppId;
  onOpenAuthCenter: (target: AuthCenterTarget) => void;
  isProxyTakeover: boolean;
  currentProviderId: string;
}

function ProviderSession({
  store,
  request,
  active,
  isProxyTakeover,
  currentProviderId,
  onOpenAuthCenter,
}: Omit<EditProviderHostProps, "appId"> & {
  request: EditProviderRequest;
  active: boolean;
}) {
  const { appId, provider, modeView } = request;
  const appState = useLastValidValue(
    active ? { isProxyTakeover, currentProviderId } : null,
  );
  const { addProvider, updateProvider } = useProviderActions(appId);
  const [container] = useState(() => document.createElement("div"));
  const context = useMemo(() => ({ active, container }), [active, container]);
  // 保持 React 表单挂载，只把当前应用的 DOM 接入页面，避免保存按钮提交其他应用的同名表单。
  useLayoutEffect(() => {
    if (!active) return;
    container.style.display = "contents";
    (document.getElementById("content-area") ?? document.body).appendChild(
      container,
    );
    return () => container.remove();
  }, [active, container]);
  const handleOpenChange = useCallback(
    (open: boolean) => {
      if (!open) store.close(appId, request);
    },
    [store, appId, request],
  );
  return createPortal(
    <EditorContext.Provider value={context}>
      <Suspense fallback={null}>
        {provider ? (
          <EditProviderDialog
            open
            provider={provider}
            appId={appId}
            modeView={modeView}
            onOpenChange={handleOpenChange}
            onSubmit={({ provider, originalId, editorSave }) =>
              updateProvider(provider, originalId, editorSave)
            }
            isProxyTakeover={appState?.isProxyTakeover}
            isCurrent={provider.id === appState?.currentProviderId}
          />
        ) : (
          <AddProviderDialog
            open
            appId={appId}
            modeView={modeView}
            onOpenChange={handleOpenChange}
            onSubmit={addProvider}
            onOpenAuthCenter={onOpenAuthCenter}
          />
        )}
      </Suspense>
    </EditorContext.Provider>,
    container,
  );
}

export function EditProviderHost({
  store,
  appId,
  ...props
}: EditProviderHostProps) {
  const sessions = useSyncExternalStore(store.subscribe, store.getSnapshot);
  useEffect(() => preloadOnIdle(loadEdit), []);
  useEffect(() => preloadOnIdle(loadAdd), []);
  return Array.from(sessions.values(), (request) => (
    <ProviderSession
      key={request.appId}
      store={store}
      request={request}
      active={request.appId === appId}
      {...props}
    />
  ));
}

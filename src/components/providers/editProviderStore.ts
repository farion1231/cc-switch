import { useState } from "react";
import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import type { AppMode } from "@/types/proxy";

export type EditProviderRequest = {
  appId: AppId;
  provider?: Provider;
  modeView?: AppMode;
};

// 每个应用最多保留一个新增或编辑会话。只有宿主订阅，打开面板不重绘整个供应商列表。
export function createEditProviderStore() {
  let sessions = new Map<AppId, EditProviderRequest>();
  const listeners = new Set<() => void>();
  const emit = () => listeners.forEach((listener) => listener());
  function start(request: EditProviderRequest) {
    // 托盘的新增快捷入口也不能覆盖已经打开的草稿。
    if (sessions.has(request.appId)) return;
    sessions = new Map(sessions).set(request.appId, request);
    emit();
  }
  return {
    open: (appId: AppId, provider: Provider, modeView?: AppMode) =>
      start({ appId, provider, modeView }),
    add: (appId: AppId, modeView?: AppMode) => start({ appId, modeView }),
    has: (appId: AppId) => sessions.has(appId),
    close(appId: AppId, expected?: EditProviderRequest) {
      if (
        !sessions.has(appId) ||
        (expected && sessions.get(appId) !== expected)
      )
        return;
      sessions = new Map(sessions);
      sessions.delete(appId);
      emit();
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot: () => sessions,
  };
}

export type EditProviderStore = ReturnType<typeof createEditProviderStore>;

export function useCreateEditProviderStore() {
  return useState(createEditProviderStore)[0];
}

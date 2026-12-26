import { useCallback, useMemo } from "react";
import {
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
  type DragEndEvent,
} from "@dnd-kit/core";
import { arrayMove, sortableKeyboardCoordinates } from "@dnd-kit/sortable";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "@/lib/toast";
import { useTranslation } from "react-i18next";
import type { Provider } from "@/types";
import { providersApi, type AppId } from "@/lib/api";
import { isTourDemoProvider } from "@/lib/onboardingTour";
import { appHas } from "@/config/appSpecs";
import { getLocaleFromLanguage } from "@/components/usage/format";

/**
 * 供应商卡片的显示顺序：有 sortIndex 的按它排在前面，其余按创建时间、再按名称。
 * 列表和复制供应商（决定副本插在哪）共用这一份规则。
 */
function sortProvidersForDisplay(
  providers: Record<string, Provider>,
  language: string,
): Provider[] {
  const locale = getLocaleFromLanguage(language);
  return Object.values(providers).sort((a, b) => {
    if (a.sortIndex !== undefined && b.sortIndex !== undefined) {
      return a.sortIndex - b.sortIndex;
    }
    if (a.sortIndex !== undefined) return -1;
    if (b.sortIndex !== undefined) return 1;

    const timeA = a.createdAt ?? 0;
    const timeB = b.createdAt ?? 0;
    if (timeA && timeB && timeA !== timeB) {
      return timeA - timeB;
    }

    return a.name.localeCompare(b.name, locale);
  });
}

/**
 * 复制供应商时副本的 sortIndex，以及为此要挪动的其他卡片。副本插在原卡后面。原卡
 * 还没有 sortIndex 时（从没拖过），先按当前显示顺序给整个列表补上序号，否则副本没有
 * 序号、会按创建时间落到列表末尾（#4234）。
 */
export function planDuplicateSortOrder(
  provider: Provider,
  providers: Record<string, Provider>,
  language: string,
): {
  newSortIndex: number | undefined;
  updates: { id: string; sortIndex: number }[];
} {
  if (provider.sortIndex !== undefined) {
    const newSortIndex = provider.sortIndex + 1;
    return {
      newSortIndex,
      updates: Object.values(providers)
        .filter(
          (p) =>
            p.sortIndex !== undefined &&
            p.sortIndex >= newSortIndex &&
            p.id !== provider.id,
        )
        .map((p) => ({ id: p.id, sortIndex: p.sortIndex! + 1 })),
    };
  }
  const ordered = sortProvidersForDisplay(providers, language);
  const position = ordered.findIndex((p) => p.id === provider.id);
  if (position === -1) {
    return { newSortIndex: undefined, updates: [] };
  }
  return {
    newSortIndex: position + 1,
    updates: ordered.map((p, index) => ({
      id: p.id,
      sortIndex: index <= position ? index : index + 1,
    })),
  };
}

export function useDragSort(providers: Record<string, Provider>, appId: AppId) {
  const queryClient = useQueryClient();
  const { t, i18n } = useTranslation();

  const sortedProviders = useMemo(
    () => sortProvidersForDisplay(providers, i18n.language ?? ""),
    [providers, i18n.language],
  );

  const sensors = useSensors(
    useSensor(PointerSensor, {
      activationConstraint: { distance: 8 },
    }),
    useSensor(KeyboardSensor, {
      coordinateGetter: sortableKeyboardCoordinates,
    }),
  );

  const handleDragEnd = useCallback(
    async (event: DragEndEvent) => {
      const { active, over } = event;
      if (
        !over ||
        active.id === over.id ||
        isTourDemoProvider(String(active.id)) ||
        isTourDemoProvider(String(over.id))
      ) {
        return;
      }

      const oldIndex = sortedProviders.findIndex(
        (provider) => provider.id === active.id,
      );
      const newIndex = sortedProviders.findIndex(
        (provider) => provider.id === over.id,
      );

      if (oldIndex === -1 || newIndex === -1) {
        return;
      }

      const reordered = arrayMove(sortedProviders, oldIndex, newIndex);
      const updates = reordered.map((provider, index) => ({
        id: provider.id,
        sortIndex: index,
      }));

      try {
        await providersApi.updateSortOrder(updates, appId);
        await queryClient.invalidateQueries({
          queryKey: ["providers", appId],
        });

        // Routing apps derive failover order from sort_index.
        if (appHas(appId, "localProxy")) {
          await queryClient.invalidateQueries({
            queryKey: ["failoverQueue", appId],
          });
        }

        // 更新托盘菜单以反映新的排序（失败不影响主操作）
        try {
          await providersApi.updateTrayMenu();
        } catch (trayError) {
          console.error("Failed to update tray menu after sort", trayError);
          // 托盘菜单更新失败不影响排序成功
        }

        toast.success(
          t("provider.sortUpdated", {
            defaultValue: "排序已更新",
          }),
          { closeButton: true },
        );
      } catch (error) {
        console.error("Failed to update provider sort order", error);
        // 排序可能已经存下、只是聚合名单没发布成：按库里的顺序重画，再拖一次会重试发布。
        void queryClient.invalidateQueries({ queryKey: ["providers", appId] });
        toast.error(
          t("provider.sortUpdateFailed", {
            defaultValue: "排序更新失败",
          }),
        );
      }
    },
    [sortedProviders, appId, queryClient, t],
  );

  return {
    sortedProviders,
    sensors,
    handleDragEnd,
  };
}

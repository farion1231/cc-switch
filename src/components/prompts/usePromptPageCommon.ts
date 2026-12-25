import React from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { promptsApi, type AppId } from "@/lib/api";
import {
  promptKeys,
  usePromptFileLocationQuery,
  useSharedPromptsQuery,
} from "@/lib/query/prompts";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { PromptMoreItem } from "./PromptPageFrame";
import {
  copyText,
  formatSize,
  promptFileName,
  showPromptToast,
} from "./promptUtils";

/** 提示词页公用：目标文件位置、写完刷新别处的缓存、复制到其他应用。 */
export function usePromptPageCommon(appId: AppId) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const location = usePromptFileLocationQuery(appId);
  const fileName = promptFileName(appId);
  const displayPath = location.data?.displayPath ?? fileName;
  const fileSize = location.data?.size ?? null;
  const fileMeta =
    fileSize === null
      ? t("prompts.fileMissing")
      : fileSize === 0
        ? t("prompts.fileEmpty")
        : formatSize(fileSize);
  const sharedPrompts = useSharedPromptsQuery().data ?? [];
  const hasSharedText = sharedPrompts.some(({ apps }) => apps.includes(appId));

  const invalidate = React.useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: promptKeys.all });
  }, [queryClient]);

  const moreItems = (
    importItem: PromptMoreItem,
    copyPath: { label: string; path: string | undefined },
  ): PromptMoreItem[] => [
    importItem,
    {
      key: "open-folder",
      label: t("prompts.openFolder"),
      onSelect: () => {
        promptsApi.openFolder(appId).catch((error: unknown) => {
          toast.error(t("prompts.openFolderFailed"), {
            description: extractErrorMessage(error) || undefined,
          });
        });
      },
    },
    {
      key: "copy-path",
      label: copyPath.label,
      onSelect: () => {
        const path = copyPath.path;
        if (!path) return;
        void copyText(path).then((ok) => {
          if (ok)
            showPromptToast(t, { title: t("prompts.copiedPath", { path }) });
          else toast.error(t("prompts.copyFailed"));
        });
      },
    },
  ];

  return {
    location,
    fileName,
    displayPath,
    fileMeta,
    sharedPrompts,
    hasSharedText,
    invalidate,
    moreItems,
  };
}

/** 启用 / 停用后 toast 的第二行：Hermes 写会话何时生效，Pi 写 /reload。 */
export function toggleEffectText(
  t: (key: string) => string,
  appId: AppId,
  enabled: boolean,
): string {
  if (appId === "hermes") {
    return t(enabled ? "prompts.toast.hermesOn" : "prompts.toast.hermesOff");
  }
  if (appId === "pi") return t("pi.prompts.reloadNotice");
  return "";
}

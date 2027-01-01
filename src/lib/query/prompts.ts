import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { promptsApi, type AppId } from "@/lib/api";
import { subscribeWindowFocus } from "@/lib/windowActivity";

/**
 * 提示词查询的 key。提示词页自己的列表走 usePromptActions；写完后 invalidate
 * `promptKeys.all`，其余读提示词的查询跟着刷新。
 */
export const promptKeys = {
  all: ["prompts"] as const,
  list: (app: AppId) => ["prompts", "list", app] as const,
  location: (app: AppId) => ["prompts", "location", app] as const,
  shared: ["prompts", "shared"] as const,
  sharedIssues: ["prompts", "sharedIssues"] as const,
};

export function useSharedPromptsQuery() {
  return useQuery({
    queryKey: promptKeys.shared,
    queryFn: () => promptsApi.getSharedPrompts(),
  });
}

export function useSharedPromptIssuesQuery() {
  const query = useQuery({
    queryKey: promptKeys.sharedIssues,
    queryFn: () => promptsApi.getSharedPromptIssues(),
  });
  const { refetch } = query;
  useEffect(() => subscribeWindowFocus(() => void refetch()), [refetch]);
  return query;
}

export function usePromptFileLocationQuery(app: AppId) {
  return useQuery({
    queryKey: promptKeys.location(app),
    queryFn: () => promptsApi.getFileLocation(app),
  });
}

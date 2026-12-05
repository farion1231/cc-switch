import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { QuotaPresentation, QuotaSourceKey } from "@/lib/api/subscription";
import { quotaViewQueryKey, type QuotaViewData } from "@/lib/query/quotaView";
import { useTauriEvent } from "./useTauriEvent";

/**
 * 后端额度仓库写入后的通知：`key` 是它在仓库里的来源键，`view` 是这个键现在的展示模型
 * （界面的额度缓存里放的就是它）。`kind` 是原始结果的形状，只作标识。
 */
interface UsageCacheUpdatedPayload {
  kind: "script" | "subscription" | "copilot" | "codebuddy" | "workbuddy";
  key?: QuotaSourceKey;
  view?: QuotaPresentation | null;
}

/**
 * 这个来源的展示模型 → 按来源键缓存的那条查询（账号的：卡片、授权中心的账号行共用；
 * 按供应商存的：那张卡的额度缓存）。没查到的模型也照写：后端每次取到一份结果（查到了、
 * 带类别的失败、带着结果的瞬时失败如上游 5xx）都发通知，模型里已经算好画什么——确定性的
 * 失败收掉旧数字、写出原因，瞬时失败在保留窗口内仍是上一次的数字（`stale`）。只有以
 * 报错告终的取数（传输层失败：断网、超时）不发通知，缓存里留着上一次的。
 *
 * 托盘替界面查的时候不问套餐名（少一次请求）：新模型没带、缓存里那份有，就留着缓存里的。
 * CodeBuddy 的缓存键带着界面语言，后端不知道，不写（它不进托盘，只有界面自己的查询会查）。
 */
function syncView(
  queryClient: QueryClient,
  key: QuotaSourceKey,
  view: QuotaPresentation | null | undefined,
) {
  const queryKey = quotaViewQueryKey(key);
  if (!queryKey || !view) return;
  queryClient.setQueryData<QuotaViewData>(queryKey, (previous) =>
    view.status === "lines" && view.planName == null && previous?.planName
      ? { ...view, planName: previous.planName }
      : view,
  );
}

/**
 * 后端额度仓库写入后会 emit `usage-cache-updated`，本 hook 按来源键把 payload 同步到
 * React Query 缓存，让托盘触发的刷新（不经前端）也能立刻反映到主界面，避免
 * React Query 与 Rust 侧两份缓存各自为战。
 */
export function useUsageCacheBridge() {
  const queryClient = useQueryClient();

  useTauriEvent<UsageCacheUpdatedPayload>("usage-cache-updated", (payload) => {
    if (payload.key) syncView(queryClient, payload.key, payload.view);
  });
}

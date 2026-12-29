import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { usageKeys } from "@/lib/query/usage";
import {
  clearScriptSnapshot,
  onScriptReset,
  refetchClearedScript,
  scriptUsageScope,
} from "@/lib/query/queries";
import { subscriptionApi } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { QuotaTier } from "@/types/subscription";
import { qwenError, qwenErrorKey, qwenTiers } from "@/lib/qwenPlan";

// The flow ID cancels only this dialog's login. The credentials never cross IPC.
export function useQwenPlan(
  app: AppId,
  providerId: string,
  active: boolean,
  saved = false,
) {
  const { t } = useTranslation();
  const cache = useQueryClient();
  const [connected, setConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [preview, setPreview] = useState<QuotaTier[]>();
  const [error, setError] = useState("");
  const pending = useRef<string | undefined>(undefined);
  const draft = useRef<string | undefined>(undefined);
  const refetchOnClose = useRef<(() => void) | undefined>(undefined);
  const generation = useRef(0);
  const queryKey = usageKeys.script(providerId, app);

  // The dialog can outlive a provider edit. A preview or disconnect begun
  // before the save must not cancel or overwrite a newer manual query.
  function beginOperation() {
    const current = ++generation.current;
    let scope = scriptUsageScope(cache, queryKey);
    return {
      current,
      clearPreviousAccount: () => {
        const entry = cache.getQueryCache().find({ queryKey, exact: true });
        if (!entry) return;
        const reset = clearScriptSnapshot(entry);
        scope = reset;
        // Closing during preview discards its reply. A mounted card still
        // needs a result even when periodic refresh is disabled.
        refetchOnClose.current = () =>
          refetchClearedScript(cache, entry, reset);
      },
      isCurrent: () =>
        generation.current === current &&
        (!saved || scriptUsageScope(cache, queryKey) === scope),
    };
  }

  useEffect(() => {
    if (!active) return;
    const refresh = () => {
      const current = ++generation.current;
      refetchOnClose.current = undefined;
      pending.current = undefined;
      draft.current = undefined;
      setError("");
      setConnected(false);
      setBusy(false);
      setPreview(undefined);
      void subscriptionApi.qwenPlanConnected(app, providerId).then(
        (linked) => {
          if (generation.current === current) setConnected(linked);
        },
        () => {
          if (generation.current === current) setError("qwenUnsupported");
        },
      );
    };
    refresh();
    const unsubscribe = onScriptReset(cache, providerId, app, refresh);
    return () => {
      unsubscribe();
      generation.current++;
      refetchOnClose.current?.();
      refetchOnClose.current = undefined;
      const flow = pending.current ?? draft.current;
      pending.current = undefined;
      draft.current = undefined;
      if (flow)
        void subscriptionApi
          .qwenPlanDisconnect(app, providerId, flow)
          .catch(() => {});
    };
  }, [active, app, providerId, cache]);

  async function check(login = false) {
    const { current, isCurrent, clearPreviousAccount } = beginOperation();
    let signedIn = false;
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      if (login) {
        const flow = crypto.randomUUID();
        pending.current = flow;
        await subscriptionApi.qwenPlanLogin(app, providerId, flow);
        if (!isCurrent()) return;
        pending.current = undefined;
        signedIn = true;
        // The native session has changed even if preview fails or the dialog closes.
        if (saved) clearPreviousAccount();
        else draft.current = flow;
        setConnected(true);
      }
      const result = await subscriptionApi.qwenPlanUsage(app, providerId);
      if (!isCurrent()) return;
      const tiers = qwenTiers(result.data ?? []);
      if (!result.success || !tiers.length)
        throw result.error || "qwenInvalidResponse";
      if (saved) {
        await cache.cancelQueries({ queryKey, exact: true });
        if (!isCurrent()) return;
        cache.setQueryData(queryKey, result);
      }
      setPreview(tiers);
      toast.success(t("usageScript.testSuccess"));
    } catch (cause) {
      if (!isCurrent() || cause === "qwenCancelled") return;
      const error = qwenErrorKey(cause);
      if (error === "qwenSignInRequired") setConnected(false);
      if (
        saved &&
        (signedIn || error === "qwenSignInRequired" || error === "qwenNoPlan")
      ) {
        await cache.cancelQueries({ queryKey, exact: true });
        if (!isCurrent()) return;
        cache.setQueryData(queryKey, { success: false, error });
      }
      setError(error);
    } finally {
      if (generation.current === current) {
        pending.current = undefined;
        setBusy(false);
      }
    }
  }

  async function disconnect() {
    const { current, isCurrent } = beginOperation();
    const flow = pending.current;
    setBusy(true);
    try {
      await subscriptionApi.qwenPlanDisconnect(app, providerId, flow);
      if (!isCurrent()) return;
      pending.current = undefined;
      draft.current = undefined;
      setConnected(false);
      setPreview(undefined);
      setError("");
      if (saved) {
        await cache.cancelQueries({ queryKey, exact: true });
        if (!isCurrent()) return;
        cache.setQueryData(queryKey, {
          success: false,
          error: "qwenSignInRequired",
        });
      }
    } catch {
      if (generation.current === current) setError("qwenNetwork");
    } finally {
      if (generation.current === current) setBusy(false);
    }
  }

  return {
    busy,
    connected,
    keepSessionAfterSave: (saving: void | Promise<boolean>) => {
      // The dialog closes before persistence finishes. A late failure must
      // release only this draft, never a newer sign-in on the same card.
      const flow = draft.current;
      draft.current = undefined;
      if (flow && saving) {
        void saving
          .catch(() => false)
          .then((ok) => {
            if (!ok)
              return subscriptionApi.qwenPlanDisconnect(app, providerId, flow);
          })
          .catch(() => {});
      }
    },
    preview,
    check,
    disconnect,
    error: error ? qwenError(t, error) : "",
  };
}

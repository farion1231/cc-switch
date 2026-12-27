import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { usageKeys } from "@/lib/query/usage";
import { subscriptionApi } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { QuotaTier } from "@/types/subscription";
import { qwenError, qwenTiers } from "@/lib/qwenPlan";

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
  const generation = useRef(0);
  const queryKey = usageKeys.script(providerId, app);

  useEffect(() => {
    if (!active) return;
    const current = ++generation.current;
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
    return () => {
      generation.current++;
      const flow = pending.current ?? draft.current;
      pending.current = undefined;
      draft.current = undefined;
      if (flow)
        void subscriptionApi
          .qwenPlanDisconnect(app, providerId, flow)
          .catch(() => {});
    };
  }, [active, app, providerId]);

  async function check(login = false) {
    const current = ++generation.current;
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      if (login) {
        const flow = crypto.randomUUID();
        pending.current = flow;
        await subscriptionApi.qwenPlanLogin(app, providerId, flow);
        if (generation.current !== current) return;
        pending.current = undefined;
        if (!saved) draft.current = flow;
        setConnected(true);
      }
      const result = await subscriptionApi.qwenPlanUsage(app, providerId);
      if (generation.current !== current) return;
      const tiers = qwenTiers(result.data ?? []);
      if (!result.success || !tiers.length)
        throw result.error || "qwenInvalidResponse";
      if (saved) {
        await cache.cancelQueries({ queryKey });
        if (generation.current !== current) return;
        cache.setQueryData(queryKey, result);
      }
      setPreview(tiers);
      toast.success(t("usageScript.testSuccess"));
    } catch (cause) {
      if (generation.current !== current) return;
      if (cause === "qwenSignInRequired") {
        setConnected(false);
        if (saved)
          cache.setQueryData(queryKey, { success: false, error: cause });
      }
      setError(typeof cause === "string" ? cause : "qwenNetwork");
    } finally {
      if (generation.current === current) {
        pending.current = undefined;
        setBusy(false);
      }
    }
  }

  async function disconnect() {
    const current = ++generation.current;
    const flow = pending.current;
    setBusy(true);
    try {
      await subscriptionApi.qwenPlanDisconnect(app, providerId, flow);
      if (generation.current !== current) return;
      pending.current = undefined;
      draft.current = undefined;
      setConnected(false);
      setPreview(undefined);
      setError("");
      if (saved) {
        await cache.cancelQueries({ queryKey });
        if (generation.current !== current) return;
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

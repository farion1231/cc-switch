import { arrayMove } from "@dnd-kit/sortable";
import type { TFunction } from "i18next";
import { toast } from "@/lib/toast";
import { piApi } from "@/lib/api";
import type { ProviderMeta } from "@/types";

/**
 * Move the model row keyed `activeKey` onto the position of `overKey`.
 *
 * Returns the input array (same reference) when the drop changes nothing, so
 * the caller can skip re-serializing the settings config.
 */
export function reorderPiModels<T extends { key: string }>(
  models: T[],
  activeKey: string,
  overKey: string,
): T[] {
  const from = models.findIndex((model) => model.key === activeKey);
  const to = models.findIndex((model) => model.key === overKey);
  if (from < 0 || to < 0 || from === to) return models;
  return arrayMove(models, from, to);
}

/**
 * Merge the per-provider "sync first model as Pi default" switch into the meta
 * that is sent with the save.
 *
 * The switch is only stored while it is on: turning it off removes the key so
 * the backend keeps its default (off) instead of persisting a stale `true`.
 */
export function buildPiProviderMeta(
  initialMeta: ProviderMeta | undefined,
  piDefaultModelSync: boolean,
): ProviderMeta | undefined {
  if (!initialMeta && !piDefaultModelSync) return undefined;
  const meta: ProviderMeta = { ...initialMeta };
  if (piDefaultModelSync) {
    meta.piDefaultModelSync = true;
  } else {
    delete meta.piDefaultModelSync;
  }
  return meta;
}

/**
 * Confirm the opt-in default-model sync after a provider was saved.
 *
 * The backend already synced as part of the save and swallowed a failed
 * `settings.json` write (the save itself must succeed). Repeating the request
 * from the form is idempotent and only exists to surface that failure as a
 * warning toast. Skipped entirely while the switch is off.
 */
export async function syncPiNativeDefaultAfterSave(
  providerKey: string,
  t: TFunction,
): Promise<void> {
  try {
    await piApi.syncNativeDefault(providerKey);
  } catch (error) {
    console.warn(
      "[PiProviderForm] Failed to sync Pi default model after save:",
      error,
    );
    toast.warning(t("pi.form.defaultModelSyncFailed"), {
      description: t("pi.form.defaultModelSyncFailedHint"),
      closeButton: true,
    });
  }
}

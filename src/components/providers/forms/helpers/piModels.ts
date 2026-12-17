import { arrayMove } from "@dnd-kit/sortable";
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

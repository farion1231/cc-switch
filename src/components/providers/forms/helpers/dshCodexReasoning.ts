import {
  PI_THINKING_LEVELS,
  type PiThinkingLevel,
} from "@/config/piThinkingProfiles";
import type { FetchedModel } from "@/lib/api/model-fetch";
import type { OpenCodeModel } from "@/types";
import { isPlainObject } from "@/lib/requestOverrides";
import { isReasoningEffortMap } from "./opencodeFormUtils";

// Wire values and native DSH level names are separate: e.g. off maps to none.
// A user may explicitly map a native level to ultra, but ultra is not a DSH key.
const WIRE_EFFORTS = new Set([
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
  "ultra",
]);
const defaultEfforts = {
  off: null,
  low: "low",
  medium: "medium",
  high: "high",
};
const wireValue = (value: string | null) => value ?? "none";

/** Fill absent declarations from the account catalog; explicit declarations only
 * narrow. Empty maps deliberately remain invalid instead of silently disabling
 * reasoning or restoring a declaration the catalog has rejected. */
export function constrainDshCodexReasoningModels(
  models: Record<string, OpenCodeModel>,
  catalog: readonly FetchedModel[],
): Record<string, OpenCodeModel> {
  return Object.fromEntries(
    Object.entries(models).map(([id, model]) => {
      if (model.reasoning === false || model.reasoningEfforts === false) {
        return [
          id,
          model.reasoningEfforts === false && model.reasoning !== true
            ? model
            : { ...model, reasoning: false, reasoningEfforts: false },
        ];
      }
      const advertised = catalog.find(
        (entry) => entry.id === id,
      )?.reasoningEfforts;
      let declared = model.reasoningEfforts;
      if (declared === undefined) {
        if (advertised !== undefined) {
          declared = Object.fromEntries(
            PI_THINKING_LEVELS.filter((level) =>
              advertised.includes(level === "off" ? "none" : level),
            ).map((level) => [level, level === "off" ? null : level]),
          );
          // A catalog explicitly describing a non-reasoning model is different
          // from unknown or unsupported reasoning capabilities.
          if (advertised.every((value) => value === "none"))
            return [
              id,
              { ...model, reasoning: false, reasoningEfforts: false },
            ];
        } else if (model.reasoning === true) {
          declared = defaultEfforts; // Matches the native writer's legacy fallback.
        } else return [id, model];
      }
      if (!isReasoningEffortMap(declared))
        return [id, { ...model, reasoningEfforts: {} }];
      const efforts = Object.fromEntries(
        Object.entries(declared).filter(
          ([, value]) =>
            WIRE_EFFORTS.has(wireValue(value)) &&
            (advertised === undefined || advertised.includes(wireValue(value))),
        ),
      );
      if (
        declared === model.reasoningEfforts &&
        Object.keys(efforts).length === Object.keys(declared).length
      )
        return [id, model];
      return [id, { ...model, reasoningEfforts: efforts }];
    }),
  );
}

/** Validate the native schema even when no provider-wide effort is selected. */
export function dshCodexReasoningModelsValid(
  models: Record<string, OpenCodeModel>,
): boolean {
  return Object.values(models).every(
    (model) =>
      model.reasoning === false ||
      model.reasoningEfforts === false ||
      model.reasoningEfforts === undefined ||
      (isReasoningEffortMap(model.reasoningEfforts) &&
        Object.keys(model.reasoningEfforts).some((level) => level !== "off") &&
        Object.values(model.reasoningEfforts).every((value) =>
          WIRE_EFFORTS.has(wireValue(value)),
        )),
  );
}

/** A provider default must be executable by every explicitly configured model. */
export function dshCodexReasoningChoices(
  models: Record<string, OpenCodeModel>,
  catalog: readonly FetchedModel[],
): PiThinkingLevel[] {
  const effective = constrainDshCodexReasoningModels(models, catalog);
  if (!dshCodexReasoningModelsValid(effective)) return [];
  if (Object.keys(effective).length === 0) {
    // Do not claim every native level works just because no model is configured.
    return catalog.length === 0
      ? []
      : PI_THINKING_LEVELS.filter((level) =>
          catalog.every((model) =>
            model.reasoningEfforts?.includes(level === "off" ? "none" : level),
          ),
        );
  }
  return PI_THINKING_LEVELS.filter((level) =>
    Object.values(effective).every(
      (model) =>
        model.reasoning !== false &&
        isReasoningEffortMap(model.reasoningEfforts) &&
        Object.prototype.hasOwnProperty.call(model.reasoningEfforts, level),
    ),
  );
}

function isReasoningEffortEdit(
  value: unknown,
): value is Record<string, string | null> {
  return (
    isReasoningEffortMap(value) ||
    (isPlainObject(value) && Object.keys(value).length === 0)
  );
}

/** Preserve raw reasoning declarations when a user edits unrelated preview fields.
 * Capability filtering is an account-specific projection, not a draft edit. */
export function mergeDshCodexModelEdits(
  original: Record<string, OpenCodeModel>,
  preview: Record<string, OpenCodeModel>,
  edited: Record<string, OpenCodeModel>,
  catalog: readonly FetchedModel[] = [],
): Record<string, OpenCodeModel> {
  return Object.fromEntries(
    Object.entries(edited).map(([id, model]) => {
      const sourceId = Object.prototype.hasOwnProperty.call(original, id)
        ? id
        : Object.keys(preview).find(
            (key) => !(key in edited) && preview[key] === model,
          );
      if (!sourceId) return [id, model];
      const next = { ...model };
      const before = preview[sourceId];
      // A rename can be followed synchronously by cached metadata fill. The row
      // did not exist in this render, so that callback cannot express a new user
      // reasoning edit. Preserve the raw declaration carried by the rename.
      for (const key of ["reasoning", "reasoningEfforts"] as const) {
        if (
          !before ||
          JSON.stringify(model[key]) === JSON.stringify(before[key])
        ) {
          if (original[sourceId][key] === undefined) delete next[key];
          else Object.assign(next, { [key]: original[sourceId][key] });
        } else if (
          key === "reasoningEfforts" &&
          isReasoningEffortMap(original[sourceId][key]) &&
          isReasoningEffortMap(before[key]) &&
          isReasoningEffortEdit(model[key])
        ) {
          const raw = { ...original[sourceId][key] };
          const shown = before[key];
          const changes = model[key];
          for (const level of new Set([
            ...Object.keys(shown),
            ...Object.keys(changes),
          ])) {
            if (shown[level] !== changes[level]) {
              if (Object.prototype.hasOwnProperty.call(changes, level))
                raw[level] = changes[level];
              else delete raw[level];
            }
          }
          next.reasoningEfforts = raw;
        }
      }
      if (
        before?.reasoningEfforts === false &&
        isReasoningEffortMap(model.reasoningEfforts)
      ) {
        const advertised = catalog.find(
          (entry) => entry.id === id,
        )?.reasoningEfforts;
        if (
          advertised !== undefined &&
          advertised.every((effort) => effort === "none")
        ) {
          next.reasoning = false;
          next.reasoningEfforts = false;
        } else if (isReasoningEffortMap(original[sourceId].reasoningEfforts)) {
          next.reasoningEfforts = original[sourceId].reasoningEfforts;
        } else if (
          catalog.some(
            (entry) => entry.id === id && entry.reasoningEfforts !== undefined,
          )
        ) {
          next.reasoningEfforts = constrainDshCodexReasoningModels(
            { [id]: { name: model.name } },
            catalog,
          )[id].reasoningEfforts;
        }
      }
      return [id, next];
    }),
  );
}

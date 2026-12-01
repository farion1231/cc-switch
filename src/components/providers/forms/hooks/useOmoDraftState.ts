import { useMemo, useState } from "react";
import { z } from "zod";
import { buildOmoProfilePreview, parseOmoOtherFieldsObject } from "@/types/omo";

type Entries = Record<string, Record<string, unknown>>;
const emptyEntries: Entries = {};
const entries = z
  .record(z.string(), z.record(z.string(), z.unknown()))
  .optional();
const slimProfile = z.object({ agents: entries }).passthrough();
const standardProfile = slimProfile.extend({ categories: entries });

interface Draft {
  agents?: Entries;
  categories?: Entries;
  otherFieldsStr: string;
  // Keep the user's spelling and incomplete edits until a structured field changes.
  jsonText?: string;
  jsonError?: { key: string; field?: string };
}

export function useOmoDraftState({
  initialOmoSettings,
  category,
}: {
  initialOmoSettings?: Record<string, unknown>;
  category?: string;
}) {
  const isSlim = category === "omo-slim";
  const [draft, setDraft] = useState<Draft>(() => ({
    agents: initialOmoSettings?.agents as Entries | undefined,
    categories: initialOmoSettings?.categories as Entries | undefined,
    otherFieldsStr: initialOmoSettings?.otherFields
      ? JSON.stringify(initialOmoSettings.otherFields, null, 2)
      : "",
  }));

  const configJson = useMemo(
    () =>
      draft.jsonText ??
      JSON.stringify(
        buildOmoProfilePreview(
          draft.agents,
          draft.categories,
          draft.otherFieldsStr,
          { slim: isSlim },
        ),
        null,
        2,
      ),
    [draft, isSlim],
  );

  function changeJson(text: string) {
    let value: unknown;
    try {
      value = JSON.parse(text);
    } catch {
      setDraft((prev) => ({
        ...prev,
        jsonText: text,
        jsonError: { key: "jsonEditor.invalidJson" },
      }));
      return;
    }
    const parsed = (isSlim ? slimProfile : standardProfile).safeParse(value);
    if (!parsed.success) {
      const field = parsed.error.issues[0].path.join(".");
      const jsonError = field
        ? { key: "omo.jsonMustBeObject", field }
        : { key: "jsonEditor.mustBeObject" };
      setDraft((prev) => ({ ...prev, jsonText: text, jsonError }));
      return;
    }

    const { agents, ...otherFields } = parsed.data;
    const categories = isSlim
      ? undefined
      : (otherFields.categories as Entries | undefined);
    if (!isSlim) delete otherFields.categories;
    setDraft({
      agents,
      categories,
      otherFieldsStr: Object.keys(otherFields).length
        ? JSON.stringify(otherFields, null, 2)
        : "",
      jsonText: text,
    });
  }

  function changeFields(
    patch: Partial<Pick<Draft, "agents" | "categories" | "otherFieldsStr">>,
  ) {
    setDraft((prev) =>
      prev.jsonError ? prev : { ...prev, ...patch, jsonText: undefined },
    );
  }

  return {
    omoAgents: draft.agents ?? emptyEntries,
    setOmoAgents: (value: Entries) =>
      changeFields({ agents: Object.keys(value).length ? value : undefined }),
    omoCategories: draft.categories ?? emptyEntries,
    setOmoCategories: (value: Entries) =>
      changeFields({
        categories: Object.keys(value).length ? value : undefined,
      }),
    omoOtherFieldsStr: draft.otherFieldsStr,
    setOmoOtherFieldsStr: (otherFieldsStr: string) =>
      changeFields({ otherFieldsStr }),
    configJson,
    changeJson,
    jsonError: draft.jsonError,
    getSettingsConfig: () => ({
      agents: draft.agents,
      categories: isSlim ? undefined : draft.categories,
      otherFields: parseOmoOtherFieldsObject(draft.otherFieldsStr),
    }),
    resetOmoDraftState: () => setDraft({ otherFieldsStr: "" }),
  };
}

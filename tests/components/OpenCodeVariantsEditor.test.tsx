import {
  fireEvent,
  render as rawRender,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ComponentProps, PropsWithChildren } from "react";
import { useForm } from "react-hook-form";
import { describe, expect, it, vi } from "vitest";
import {
  createTestQueryClient,
  renderWithQueryClient as render,
} from "../utils/testQueryClient";
import { OpenCodeFormFields } from "@/components/providers/forms/OpenCodeFormFields";
import { Form } from "@/components/ui/form";
import { OPENCODE_PRESET_MODEL_VARIANTS } from "@/config/opencodeProviderPresets";
import { providersApi } from "@/lib/api/providers";
import { useProvidersQuery } from "@/lib/query/queries";
import {
  canMoveVariantKey,
  createStandardVariantConfig,
  extractVariantFields,
  fillStandardOpencodeVariants,
  getOpencodeVariantProfile,
  hasAllPresetOpencodeVariants,
  isCanonicalVariantOrder,
  isIntegerIndexVariantKey,
  isOpencodeVariantsMap,
  moveVariantKey,
  OPENCODE_STANDARD_VARIANT_LEVELS,
  parseIncludeInput,
  patchVariantConfig,
  pruneVariantRenames,
  recordVariantRename,
  renameVariantKey,
  toggleOpencodeVariant,
} from "@/components/providers/forms/helpers/opencodeVariants";
import type { OpenCodeModel, Provider } from "@/types";

type OpenCodeFormFieldsProps = ComponentProps<typeof OpenCodeFormFields>;

const FormShell = ({ children }: PropsWithChildren) => {
  const form = useForm();
  return <Form {...form}>{children}</Form>;
};

const renderForm = (overrides: Partial<OpenCodeFormFieldsProps> = {}) => {
  const props: OpenCodeFormFieldsProps = {
    npm: "@ai-sdk/openai",
    onNpmChange: vi.fn(),
    apiKey: "sk-test",
    onApiKeyChange: vi.fn(),
    category: "custom",
    shouldShowApiKeyLink: false,
    websiteUrl: "",
    baseUrl: "https://api.example.com/v1",
    onBaseUrlChange: vi.fn(),
    headers: {},
    onHeadersChange: vi.fn(),
    models: {
      "gpt-5": {
        name: "GPT-5",
      },
    },
    onModelsChange: vi.fn(),
    extraOptions: {},
    onExtraOptionsChange: vi.fn(),
    ...overrides,
  };

  return {
    props,
    ...render(
      <FormShell>
        <OpenCodeFormFields {...props} />
      </FormShell>,
    ),
  };
};

const expandFirstModel = () => {
  fireEvent.click(screen.getByRole("button", { name: "Toggle model details" }));
};

const openVariantsDropdown = () => {
  fireEvent.click(screen.getByRole("combobox", { name: "Reasoning Variants" }));
};

describe("opencodeVariants helpers", () => {
  it("validates only plain-object-of-plain-objects as V1 variants maps", () => {
    expect(isOpencodeVariantsMap({})).toBe(true);
    expect(
      isOpencodeVariantsMap({
        none: { disabled: true },
        max: { reasoningEffort: "max" },
      }),
    ).toBe(true);
    expect(isOpencodeVariantsMap([{ id: "low" }])).toBe(false);
    expect(isOpencodeVariantsMap("invalid")).toBe(false);
    expect(isOpencodeVariantsMap({ bad: "string" })).toBe(false);
    expect(isOpencodeVariantsMap({ bad: null })).toBe(false);
  });

  it("produces package- and model-safe defaults without leaking OpenAI-only fields", () => {
    // OpenAI Responses: full 3 fields
    expect(
      createStandardVariantConfig("max", "@ai-sdk/openai", "gpt-5"),
    ).toEqual({
      reasoningEffort: "max",
      reasoningSummary: "auto",
      include: ["reasoning.encrypted_content"],
    });

    // OpenAI-compatible: only reasoningEffort (no reasoningSummary / include)
    expect(
      createStandardVariantConfig(
        "high",
        "@ai-sdk/openai-compatible",
        "deepseek-r1",
      ),
    ).toEqual({
      reasoningEffort: "high",
    });

    // Anthropic 4.6 models: adaptive + display: "summarized", 4 levels (no xhigh)
    for (const model of ["claude-sonnet-4-6", "claude-opus-4-6"] as const) {
      const profile = getOpencodeVariantProfile("@ai-sdk/anthropic", model);
      expect(profile.presetLevels).toEqual(["low", "medium", "high", "max"]);
      expect(profile.createConfig("high")).toEqual({
        thinking: { type: "adaptive", display: "summarized" },
        effort: "high",
      });
      expect(profile.createConfig("xhigh")).toEqual({});
      expect(profile.createConfig("none")).toEqual({});
    }

    // Anthropic >= 4.7 models (including Haiku 5.5, Opus 4.7/4.8, 5.x, Mythos Preview):
    // adaptive + display: "summarized", 5 levels including xhigh
    for (const model of [
      "claude-haiku-5-5",
      "claude-opus-4-7",
      "claude-opus-4-8",
      "claude-opus-5-5",
      "claude-mythos-preview",
    ] as const) {
      const profile = getOpencodeVariantProfile("@ai-sdk/anthropic", model);
      expect(profile.presetLevels).toEqual([
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
      ]);
      expect(profile.createConfig("xhigh")).toEqual({
        thinking: { type: "adaptive", display: "summarized" },
        effort: "xhigh",
      });
      expect(profile.createConfig("none")).toEqual({});
    }

    // Anthropic explicit legacy thinking models (<= 4.5, 3.7): budget-based enabled thinking
    for (const model of [
      "claude-opus-4-5-20251101",
      "claude-sonnet-4-20250514",
      "claude-3-7-sonnet-20250219",
    ] as const) {
      const legacyAnthropic = getOpencodeVariantProfile(
        "@ai-sdk/anthropic",
        model,
      );
      expect(legacyAnthropic.presetLevels).toEqual([
        "low",
        "medium",
        "high",
        "max",
      ]);
      expect(legacyAnthropic.createConfig("high")).toEqual({
        thinking: { type: "enabled", budgetTokens: 16000 },
      });
    }

    // Google Gemini 3.7 / 3.8 Flash and Gemini 4 Argon / Carbon: low..high only (no minimal)
    for (const model of [
      "gemini-3.8-flash",
      "gemini-3.7-flash",
      "gemini-4-argon",
      "gemini-4-carbon",
    ] as const) {
      const profile = getOpencodeVariantProfile("@ai-sdk/google", model);
      expect(profile.presetLevels).toEqual(["low", "medium", "high"]);
      expect(profile.createConfig("medium")).toEqual({
        thinkingConfig: { includeThoughts: true, thinkingLevel: "medium" },
      });
      expect(profile.createConfig("minimal")).toEqual({});
      expect(profile.createConfig("max")).toEqual({});
    }

    // Google Gemini 3 Pro: low and high only (no minimal, no medium)
    const gemini3Pro = getOpencodeVariantProfile(
      "@ai-sdk/google",
      "gemini-3-pro",
    );
    expect(gemini3Pro.presetLevels).toEqual(["low", "high"]);
    expect(gemini3Pro.createConfig("medium")).toEqual({});

    // Google confirmed minimal-capable models: 3.0 Flash, 3.6 Flash, Flash-Lite
    for (const model of [
      "gemini-3-flash",
      "gemini-3.6-flash",
      "gemini-3.8-flash-lite",
    ] as const) {
      const profile = getOpencodeVariantProfile("@ai-sdk/google", model);
      expect(profile.presetLevels).toEqual([
        "minimal",
        "low",
        "medium",
        "high",
      ]);
      expect(profile.createConfig("minimal")).toEqual({
        thinkingConfig: { includeThoughts: true, thinkingLevel: "minimal" },
      });
    }

    // Google Gemini 2.5: thinkingBudget instead of thinkingLevel
    const gemini25 = getOpencodeVariantProfile(
      "@ai-sdk/google",
      "gemini-2.5-flash",
    );
    expect(gemini25.presetLevels).toEqual(["low", "medium", "high"]);
    expect(gemini25.createConfig("high")).toEqual({
      thinkingConfig: { includeThoughts: true, thinkingBudget: 24576 },
    });

    // Bedrock, non-thinking legacy Claude, non-chat/tiered Gemini, and unrecognized models: no guessed defaults
    for (const [pkg, model] of [
      ["@ai-sdk/amazon-bedrock", "global.anthropic.claude-opus-5"],
      ["@ai-sdk/anthropic", "claude-3-5-sonnet"],
      ["@ai-sdk/anthropic", "my-custom-alias"],
      ["@ai-sdk/google", "gemini-3-pro-high"],
      ["@ai-sdk/google", "gemini-2.5-flash-image"],
      ["@ai-sdk/google", "custom-google-model"],
      ["@custom/sdk", "any-model"],
    ] as const) {
      const profile = getOpencodeVariantProfile(pkg, model);
      expect(profile.presetLevels).toEqual([]);
      expect(profile.createConfig("high")).toEqual({});
    }
  });

  it("fills package-scoped preset levels in canonical order while preserving customizations", () => {
    const filled = fillStandardOpencodeVariants(
      {
        max: { reasoningEffort: "max", textVerbosity: "high" },
        custom: { effort: "custom" },
        none: { disabled: true },
      },
      "@ai-sdk/openai",
      "gpt-5",
    );

    expect(Object.keys(filled)).toEqual([
      ...OPENCODE_STANDARD_VARIANT_LEVELS,
      "custom",
    ]);
    expect(filled.none).toEqual({ disabled: true });
    expect(filled.max).toEqual({
      reasoningEffort: "max",
      textVerbosity: "high",
    });
    expect(filled.low).toEqual({
      reasoningEffort: "low",
      reasoningSummary: "auto",
      include: ["reasoning.encrypted_content"],
    });
    expect(filled.custom).toEqual({ effort: "custom" });
    expect(
      hasAllPresetOpencodeVariants(filled, OPENCODE_STANDARD_VARIANT_LEVELS),
    ).toBe(true);

    // Anthropic 4.6 fill generates 4 levels; 4.7+ (e.g. Haiku 5.5) generates 5 levels incl. xhigh
    const anthropic46Filled = fillStandardOpencodeVariants(
      undefined,
      "@ai-sdk/anthropic",
      "claude-opus-4-6",
    );
    expect(Object.keys(anthropic46Filled)).toEqual([
      "low",
      "medium",
      "high",
      "max",
    ]);
    expect(anthropic46Filled.high).toEqual({
      thinking: { type: "adaptive", display: "summarized" },
      effort: "high",
    });

    const haiku55Filled = fillStandardOpencodeVariants(
      undefined,
      "@ai-sdk/anthropic",
      "claude-haiku-5-5",
    );
    expect(Object.keys(haiku55Filled)).toEqual([
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]);
    expect(haiku55Filled.xhigh).toEqual({
      thinking: { type: "adaptive", display: "summarized" },
      effort: "xhigh",
    });
  });

  it("detects canonical order only when all custom keys come after preset keys", () => {
    const presets = ["low", "medium", "high"];
    expect(isCanonicalVariantOrder(["low", "high", "turbo"], presets)).toBe(
      true,
    );
    expect(isCanonicalVariantOrder(["low", "turbo", "high"], presets)).toBe(
      false,
    );
    expect(isCanonicalVariantOrder(["turbo", "low", "high"], presets)).toBe(
      false,
    );
    expect(isCanonicalVariantOrder(["high", "low"], presets)).toBe(false);
  });

  it("toggles levels in canonical order and removes variants when the last level is unchecked", () => {
    const first = toggleOpencodeVariant(
      undefined,
      "high",
      "@ai-sdk/openai-compatible",
      "deepseek-r1",
    );
    expect(first).toEqual({ high: { reasoningEffort: "high" } });

    const second = toggleOpencodeVariant(
      first,
      "low",
      "@ai-sdk/openai-compatible",
      "deepseek-r1",
    );
    expect(Object.keys(second!)).toEqual(["low", "high"]);

    const third = toggleOpencodeVariant(
      second,
      "high",
      "@ai-sdk/openai-compatible",
      "deepseek-r1",
    );
    expect(Object.keys(third!)).toEqual(["low"]);

    const cleared = toggleOpencodeVariant(
      third,
      "low",
      "@ai-sdk/openai-compatible",
      "deepseek-r1",
    );
    expect(cleared).toBeUndefined();
  });

  it("extracts and patches fields without stripping untouched explicit false or empty include", () => {
    const raw = {
      disabled: false,
      include: [],
      textVerbosity: "low",
    };
    expect(extractVariantFields(raw)).toEqual({
      disabled: false,
      reasoningEffort: "",
      reasoningSummary: "",
      include: [],
      extra: { textVerbosity: "low" },
    });

    // Editing only an extra field preserves explicit `disabled: false` and `include: []`.
    expect(
      patchVariantConfig(raw, { extra: { textVerbosity: "medium" } }),
    ).toEqual({
      disabled: false,
      include: [],
      textVerbosity: "medium",
    });

    // Actively clearing `include` removes the field.
    expect(
      patchVariantConfig(
        {
          reasoningEffort: "high",
          include: ["reasoning.encrypted_content"],
        },
        { include: undefined },
      ),
    ).toEqual({
      reasoningEffort: "high",
    });

    // Non-matching structured field types stay in extra rather than being dropped.
    const exotic = { include: true, reasoningEffort: 42 };
    const exoticFields = extractVariantFields(exotic);
    expect(exoticFields.include).toBeUndefined();
    expect(exoticFields.reasoningEffort).toBe("");
    expect(exoticFields.extra).toEqual(exotic);
    expect(patchVariantConfig(exotic, { disabled: true })).toEqual({
      ...exotic,
      disabled: true,
    });
  });

  it("parses include input, moves keys up/down, and renames keys in place", () => {
    expect(
      parseIncludeInput(
        " reasoning.encrypted_content, custom.item , reasoning.encrypted_content ",
      ),
    ).toEqual(["reasoning.encrypted_content", "custom.item"]);
    expect(parseIncludeInput("  ,  ")).toBeUndefined();

    const map = {
      low: { reasoningEffort: "low" },
      medium: { reasoningEffort: "medium" },
      high: { reasoningEffort: "high" },
    };
    expect(Object.keys(moveVariantKey(map, "high", -1)!)).toEqual([
      "low",
      "high",
      "medium",
    ]);
    expect(moveVariantKey(map, "low", -1)).toBeNull();
    expect(moveVariantKey(map, "high", 1)).toBeNull();

    expect(renameVariantKey(map, "medium", "low")).toBeNull();
    expect(renameVariantKey(map, "medium", "   ")).toBeNull();
    const renamed = renameVariantKey(map, "medium", "mid")!;
    expect(Object.keys(renamed)).toEqual(["low", "mid", "high"]);
    expect(renamed.mid).toEqual({ reasoningEffort: "medium" });
  });
});

describe("OpenCodeVariantsEditor dropdown integration in OpenCodeFormFields", () => {
  it("is visible as a dropdown even when reasoning is not set and displays package defaults inside", () => {
    renderForm({
      npm: "@ai-sdk/openai",
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: {
            none: { disabled: true },
            low: { reasoningEffort: "low" },
            medium: { reasoningEffort: "medium" },
            high: { reasoningEffort: "high" },
            max: { reasoningEffort: "max" },
          },
        },
      },
    });

    expandFirstModel();

    const trigger = screen.getByRole("combobox", {
      name: "Reasoning Variants",
    });
    expect(trigger).toHaveTextContent("low → high, max");
    // Valid object variants are managed by the dropdown, not duplicated in Model Properties.
    expect(screen.queryByDisplayValue("variants")).not.toBeInTheDocument();

    openVariantsDropdown();
    expect(
      screen.getByText("Package defaults (@ai-sdk/openai): none → xhigh"),
    ).toBeInTheDocument();
    expect(screen.getByText("Disabled")).toBeInTheDocument();
  });

  it("keeps malformed non-object variants editable in Model Properties instead of hiding them", () => {
    renderForm({
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: [{ id: "low" }],
        },
      },
    });

    expandFirstModel();
    expect(
      screen.queryByRole("combobox", { name: "Reasoning Variants" }),
    ).not.toBeInTheDocument();
    expect(screen.getByDisplayValue("variants")).toBeInTheDocument();
  });

  it.each(["mcode", "dsh"] as const)(
    "does not render the OpenCode variants dropdown for %s dialect",
    (dialect) => {
      renderForm({ modelDialect: dialect });
      expandFirstModel();
      expect(
        screen.queryByRole("combobox", { name: "Reasoning Variants" }),
      ).not.toBeInTheDocument();
    },
  );

  it("scopes presets and fill button by package and omits guessed defaults for Bedrock", () => {
    const onModelsChange = vi.fn();
    renderForm({
      npm: "@ai-sdk/amazon-bedrock",
      models: { "global.anthropic.claude-opus-5": { name: "Claude Opus 5" } },
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();

    expect(
      screen.queryByRole("button", { name: /Fill .* levels/i }),
    ).not.toBeInTheDocument();
    const searchInput = screen.getByRole("textbox", {
      name: "Search or type a custom level...",
    });
    fireEvent.change(searchInput, { target: { value: "high" } });
    fireEvent.click(
      screen.getByRole("button", { name: 'Add custom level "high"' }),
    );
    expect(onModelsChange.mock.calls.at(-1)![0]).toEqual({
      "global.anthropic.claude-opus-5": {
        name: "Claude Opus 5",
        variants: { high: {} },
      },
    });
  });

  it("toggles levels, fills presets, adds custom levels, reorders, and clears", () => {
    const onModelsChange = vi.fn();
    const { props, rerender } = renderForm({ onModelsChange });

    expandFirstModel();
    openVariantsDropdown();

    // Fill 7 standard levels in one click
    fireEvent.click(screen.getByRole("button", { name: "Fill 7 levels" }));
    const filledModels = onModelsChange.mock.calls.at(-1)![0];
    expect(Object.keys(filledModels["gpt-5"].variants)).toEqual([
      "none",
      "minimal",
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]);

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={filledModels} />
      </FormShell>,
    );
    expect(
      screen.getByRole("combobox", {
        name: "Reasoning Variants",
        hidden: true,
      }),
    ).toHaveTextContent("none → max");
    expect(
      screen.getByRole("button", { name: "Fill 7 levels" }),
    ).toBeDisabled();

    // Move `max` up one slot
    fireEvent.click(screen.getByRole("button", { name: "Move max up" }));
    const movedModels = onModelsChange.mock.calls.at(-1)![0];
    expect(Object.keys(movedModels["gpt-5"].variants)).toEqual([
      "none",
      "minimal",
      "low",
      "medium",
      "high",
      "max",
      "xhigh",
    ]);

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={movedModels} />
      </FormShell>,
    );

    // Clear removes the `variants` property completely
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(onModelsChange.mock.calls.at(-1)![0]).toEqual({
      "gpt-5": { name: "GPT-5" },
    });

    rerender(
      <FormShell>
        <OpenCodeFormFields
          {...props}
          models={{ "gpt-5": { name: "GPT-5" } }}
        />
      </FormShell>,
    );

    // Type a custom level name in the dropdown search input and add it (creates empty {})
    const searchInput = screen.getByRole("textbox", {
      name: "Search or type a custom level...",
    });
    fireEvent.change(searchInput, { target: { value: "turbo" } });
    fireEvent.click(
      screen.getByRole("button", { name: 'Add custom level "turbo"' }),
    );
    const customModels = onModelsChange.mock.calls.at(-1)![0];
    expect(customModels["gpt-5"].variants).toEqual({ turbo: {} });
  });

  it("visually moves a custom variant above a preset variant in the dropdown list", () => {
    const onModelsChange = vi.fn();
    const initialModels = {
      "gpt-5": {
        name: "GPT-5",
        variants: {
          low: { reasoningEffort: "low" },
          high: { reasoningEffort: "high" },
          turbo: {},
        },
      },
    };
    const { props, rerender } = renderForm({
      models: initialModels,
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();

    fireEvent.click(screen.getByRole("button", { name: "Move turbo up" }));
    const afterMove = onModelsChange.mock.calls.at(-1)![0];
    expect(Object.keys(afterMove["gpt-5"].variants)).toEqual([
      "low",
      "turbo",
      "high",
    ]);

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={afterMove} />
      </FormShell>,
    );

    // Rendered list must reflect `low`, `turbo`, `high` in exact saved order
    const checkedLabels = screen
      .getAllByRole("checkbox")
      .filter((el) => el.getAttribute("aria-checked") === "true")
      .map((el) => el.querySelector("span")?.textContent);
    expect(checkedLabels).toEqual(["low", "turbo", "high"]);
  });

  it("flushes pending Variant ID and include drafts when closing the popover without blurring", () => {
    const onModelsChange = vi.fn();
    renderForm({
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: {
            low: { reasoningEffort: "low" },
            high: { reasoningEffort: "high" },
          },
        },
      },
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();
    fireEvent.click(
      screen.getByRole("button", { name: "Edit low parameters" }),
    );

    // Edit Variant ID and include without blurring either input
    fireEvent.change(screen.getByLabelText("Variant ID"), {
      target: { value: "fast" },
    });
    fireEvent.change(screen.getByLabelText("include"), {
      target: { value: "reasoning.encrypted_content" },
    });
    expect(onModelsChange).not.toHaveBeenCalled();

    // Dismiss the popover directly (Escape / outside click triggers onOpenChange(false))
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });

    expect(onModelsChange).toHaveBeenCalledTimes(1);
    const saved = onModelsChange.mock.calls[0][0]["gpt-5"].variants;
    expect(Object.keys(saved)).toEqual(["fast", "high"]);
    expect(saved.fast).toEqual({
      reasoningEffort: "low",
      include: ["reasoning.encrypted_content"],
    });
  });

  it("leaves imported include entries untouched on blur and dismissal", () => {
    const onModelsChange = vi.fn();
    const low = { include: ["item", "item", "custom,value"] };
    renderForm({
      models: { "gpt-5": { name: "GPT-5", variants: { low } } },
      onModelsChange,
    });
    expandFirstModel();
    openVariantsDropdown();
    fireEvent.click(
      screen.getByRole("button", { name: "Edit low parameters" }),
    );
    const input = screen.getByLabelText("include");
    fireEvent.focus(input);
    fireEvent.blur(input);
    expect(onModelsChange).not.toHaveBeenCalled();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onModelsChange).not.toHaveBeenCalled();
  });

  it("edits individual variant parameters inside the dropdown detail view", () => {
    const onModelsChange = vi.fn();
    const initialModels = {
      "gpt-5": {
        name: "GPT-5",
        variants: {
          low: { reasoningEffort: "low" },
          high: { reasoningEffort: "high" },
        },
      },
    };
    const { props, rerender } = renderForm({
      models: initialModels,
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();

    // Open detail pane for `low`
    fireEvent.click(
      screen.getByRole("button", { name: "Edit low parameters" }),
    );

    // Duplicate rename is rejected with alert
    const idInput = screen.getByLabelText("Variant ID");
    fireEvent.change(idInput, { target: { value: "high" } });
    fireEvent.blur(idInput);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Variant ID already exists",
    );
    expect(onModelsChange).not.toHaveBeenCalled();

    // Valid rename preserves key order
    fireEvent.change(idInput, { target: { value: "fast" } });
    fireEvent.blur(idInput);
    const afterRename = onModelsChange.mock.calls.at(-1)![0];
    expect(Object.keys(afterRename["gpt-5"].variants)).toEqual([
      "fast",
      "high",
    ]);

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={afterRename} />
      </FormShell>,
    );

    // Toggle disabled switch
    fireEvent.click(
      screen.getByRole("switch", { name: "Mask / disable level" }),
    );
    const afterDisable = onModelsChange.mock.calls.at(-1)![0];
    expect(afterDisable["gpt-5"].variants.fast).toEqual({
      disabled: true,
      reasoningEffort: "low",
    });

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={afterDisable} />
      </FormShell>,
    );

    // Toggle reasoning.encrypted_content include chip
    fireEvent.click(
      screen.getByRole("button", { name: "reasoning.encrypted_content" }),
    );
    const afterInclude = onModelsChange.mock.calls.at(-1)![0];
    expect(afterInclude["gpt-5"].variants.fast.include).toEqual([
      "reasoning.encrypted_content",
    ]);

    rerender(
      <FormShell>
        <OpenCodeFormFields {...props} models={afterInclude} />
      </FormShell>,
    );

    // Extra JSON validation
    const extraTextarea = screen.getByRole("textbox", {
      name: "Extra fields (JSON)",
    });
    const callCountBeforeInvalid = onModelsChange.mock.calls.length;
    fireEvent.change(extraTextarea, { target: { value: "{bad json" } });
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Must be a valid JSON object",
    );
    expect(onModelsChange).toHaveBeenCalledTimes(callCountBeforeInvalid);

    fireEvent.change(extraTextarea, {
      target: { value: '{"textVerbosity": "medium"}' },
    });
    const afterExtra = onModelsChange.mock.calls.at(-1)![0];
    expect(afterExtra["gpt-5"].variants.fast).toEqual({
      disabled: true,
      reasoningEffort: "low",
      include: ["reasoning.encrypted_content"],
      textVerbosity: "medium",
    });

    // Navigate back to list
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(
      screen.getByRole("textbox", { name: "Search or type a custom level..." }),
    ).toBeInTheDocument();
  });

  it("preserves explicit disabled: false and include: [] when editing extra JSON, while allowing include to be cleared", () => {
    const onModelsChange = vi.fn();
    const { props, rerender } = renderForm({
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: {
            low: {
              disabled: false,
              include: [],
              textVerbosity: "low",
            },
          },
        },
      },
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();
    fireEvent.click(
      screen.getByRole("button", { name: "Edit low parameters" }),
    );

    const extraTextarea = screen.getByRole("textbox", {
      name: "Extra fields (JSON)",
    });
    fireEvent.change(extraTextarea, {
      target: { value: '{"textVerbosity": "medium"}' },
    });
    expect(onModelsChange.mock.calls.at(-1)![0]["gpt-5"].variants.low).toEqual({
      disabled: false,
      include: [],
      textVerbosity: "medium",
    });

    // Now render a variant with a non-empty include and actively clear it.
    rerender(
      <FormShell>
        <OpenCodeFormFields
          {...props}
          models={{
            "gpt-5": {
              name: "GPT-5",
              variants: {
                low: {
                  reasoningEffort: "low",
                  include: ["reasoning.encrypted_content"],
                },
              },
            },
          }}
        />
      </FormShell>,
    );
    const includeInput = screen.getByLabelText("include");
    fireEvent.change(includeInput, { target: { value: "" } });
    fireEvent.blur(includeInput);
    expect(onModelsChange.mock.calls.at(-1)![0]["gpt-5"].variants.low).toEqual({
      reasoningEffort: "low",
    });
  });

  it("preserves reordered variants across save, query invalidation, and reopen (structuralSharing disabled)", async () => {
    let storedVariants: Record<string, Record<string, unknown>> = {
      low: { reasoningEffort: "low" },
      high: { reasoningEffort: "high" },
    };

    const getAllSpy = vi
      .spyOn(providersApi, "getAll")
      .mockImplementation(async () => ({
        cpa: {
          id: "cpa",
          name: "CPA",
          settingsConfig: {
            npm: "@ai-sdk/openai-compatible",
            options: { baseURL: "https://example.com/v1", apiKey: "sk-test" },
            models: {
              "gpt-5": {
                name: "GPT-5",
                variants: { ...storedVariants },
              },
            },
          },
        } as Provider,
      }));
    const getCurrentSpy = vi
      .spyOn(providersApi, "getCurrent")
      .mockResolvedValue("cpa");

    const client = createTestQueryClient();
    const ReopenHarness = ({ openForm }: { openForm: boolean }) => {
      const { data } = useProvidersQuery("opencode");
      const models = (data?.providers.cpa?.settingsConfig?.models ??
        {}) as Record<string, OpenCodeModel>;
      if (!openForm || !data?.providers.cpa) return null;
      return (
        <FormShell>
          <OpenCodeFormFields
            npm="@ai-sdk/openai-compatible"
            onNpmChange={vi.fn()}
            apiKey="sk-test"
            onApiKeyChange={vi.fn()}
            shouldShowApiKeyLink={false}
            websiteUrl=""
            baseUrl="https://example.com/v1"
            onBaseUrlChange={vi.fn()}
            headers={{}}
            onHeadersChange={vi.fn()}
            models={models}
            onModelsChange={vi.fn()}
            extraOptions={{}}
            onExtraOptionsChange={vi.fn()}
          />
        </FormShell>
      );
    };

    try {
      const view = rawRender(
        <QueryClientProvider client={client}>
          <ReopenHarness openForm />
        </QueryClientProvider>,
      );

      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "Toggle model details" }),
        ).toBeInTheDocument(),
      );
      expandFirstModel();
      expect(
        screen.getByRole("combobox", { name: "Reasoning Variants" }),
      ).toHaveTextContent("low, high");

      // Simulate saving reordered variants (same values, reversed key order) and closing form
      storedVariants = {
        high: { reasoningEffort: "high" },
        low: { reasoningEffort: "low" },
      };
      view.rerender(
        <QueryClientProvider client={client}>
          <ReopenHarness openForm={false} />
        </QueryClientProvider>,
      );

      await client.invalidateQueries({ queryKey: ["providers", "opencode"] });
      await waitFor(() => expect(getAllSpy).toHaveBeenCalledTimes(2));

      // Reopen form from cached query data: must reflect the new `high, low` order
      view.rerender(
        <QueryClientProvider client={client}>
          <ReopenHarness openForm />
        </QueryClientProvider>,
      );
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "Toggle model details" }),
        ).toBeInTheDocument(),
      );
      expandFirstModel();
      expect(
        screen.getByRole("combobox", { name: "Reasoning Variants" }),
      ).toHaveTextContent("high, low");
    } finally {
      getAllSpy.mockRestore();
      getCurrentSpy.mockRestore();
    }
  });

  it.each(["MiniMax-M4", "MiniMax-M3.1-Flash"] as const)(
    "fills %s from built-in preset variants so none stays disabled",
    (modelId) => {
      const preset = OPENCODE_PRESET_MODEL_VARIANTS[
        "@ai-sdk/openai-compatible"
      ].find((entry) => entry.id === modelId);
      expect(preset?.variants).toBeDefined();

      const filled = fillStandardOpencodeVariants(
        undefined,
        "@ai-sdk/openai-compatible",
        modelId,
      );
      expect(filled).toEqual(preset!.variants);
      expect(filled.none).toEqual({ disabled: true });

      const onModelsChange = vi.fn();
      renderForm({
        npm: "@ai-sdk/openai-compatible",
        models: { [modelId]: { name: modelId } },
        onModelsChange,
      });

      expandFirstModel();
      openVariantsDropdown();
      fireEvent.click(screen.getByRole("button", { name: "Fill 6 levels" }));
      expect(onModelsChange.mock.calls.at(-1)![0][modelId].variants).toEqual(
        preset!.variants,
      );
      expect(
        onModelsChange.mock.calls.at(-1)![0][modelId].variants.none,
      ).toEqual({ disabled: true });
    },
  );

  it("blocks impossible numeric-index variant moves and shows why in the dropdown", () => {
    expect(isIntegerIndexVariantKey("0")).toBe(true);
    expect(isIntegerIndexVariantKey("2")).toBe(true);
    expect(isIntegerIndexVariantKey("10")).toBe(true);
    expect(isIntegerIndexVariantKey("02")).toBe(false);
    expect(isIntegerIndexVariantKey("-1")).toBe(false);
    expect(isIntegerIndexVariantKey("low")).toBe(false);

    const numericThree = { "2": {}, "10": {}, low: {} };
    expect(moveVariantKey(numericThree, "2", 1)).toBeNull();
    expect(moveVariantKey(numericThree, "10", -1)).toBeNull();
    expect(moveVariantKey(numericThree, "10", 1)).toBeNull();
    expect(moveVariantKey(numericThree, "low", -1)).toBeNull();
    expect(canMoveVariantKey(numericThree, "2", 1)).toBe(false);

    const numericFour = { "2": {}, "10": {}, low: {}, high: {} };
    expect(Object.keys(moveVariantKey(numericFour, "low", 1)!)).toEqual([
      "2",
      "10",
      "high",
      "low",
    ]);
    expect(isCanonicalVariantOrder(["2", "low", "high"], ["low", "high"])).toBe(
      false,
    );

    const onModelsChange = vi.fn();
    renderForm({
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: numericFour,
        },
      },
      onModelsChange,
    });

    expandFirstModel();
    openVariantsDropdown();

    const expectedReason =
      "Non-negative integer level names are fixed first in ascending numeric order by JSON object rules";
    for (const label of [
      "Move 2 down",
      "Move 10 up",
      "Move 10 down",
      "Move low up",
    ]) {
      const btn = screen.getByRole("button", { name: label });
      expect(btn).toBeDisabled();
      expect(btn).toHaveAttribute("title", expectedReason);
    }

    const moveLowDown = screen.getByRole("button", { name: "Move low down" });
    expect(moveLowDown).toBeEnabled();
    fireEvent.click(moveLowDown);
    expect(
      Object.keys(onModelsChange.mock.calls.at(-1)![0]["gpt-5"].variants),
    ).toEqual(["2", "10", "high", "low"]);
  });

  it("tracks transitive variant renames, prunes stale entries, and reports renames on blur and close flush", () => {
    const chain = recordVariantRename(
      recordVariantRename(undefined, "low", "mid"),
      "mid",
      "fast",
    );
    expect(chain).toEqual({ low: "fast" });
    expect(recordVariantRename(chain, "fast", "low")).toEqual({});

    expect(pruneVariantRenames(chain, { fast: {}, high: {} })).toEqual({
      low: "fast",
    });
    expect(pruneVariantRenames(chain, { low: {}, fast: {} })).toBeUndefined();
    expect(pruneVariantRenames(chain, { high: {} })).toBeUndefined();

    // Blur rename callback
    const onModelsChange = vi.fn();
    const onModelVariantRename = vi.fn();
    const { props, rerender } = renderForm({
      models: {
        "gpt-5": {
          name: "GPT-5",
          variants: { low: {}, high: {} },
        },
      },
      onModelsChange,
      onModelVariantRename,
    });

    expandFirstModel();
    openVariantsDropdown();
    fireEvent.click(
      screen.getByRole("button", { name: "Edit low parameters" }),
    );
    const idInput = screen.getByLabelText("Variant ID");
    fireEvent.change(idInput, { target: { value: "fast" } });
    fireEvent.blur(idInput);
    expect(onModelVariantRename).toHaveBeenLastCalledWith(
      "gpt-5",
      "low",
      "fast",
    );

    // Close-flush rename callback
    rerender(
      <FormShell>
        <OpenCodeFormFields
          {...props}
          models={onModelsChange.mock.calls.at(-1)![0]}
        />
      </FormShell>,
    );
    const flushedIdInput = screen.getByLabelText("Variant ID");
    fireEvent.change(flushedIdInput, { target: { value: "quick" } });
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onModelVariantRename).toHaveBeenLastCalledWith(
      "gpt-5",
      "fast",
      "quick",
    );
  });
});

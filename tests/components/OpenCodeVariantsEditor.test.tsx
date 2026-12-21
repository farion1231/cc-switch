import { fireEvent, screen } from "@testing-library/react";
import type { ComponentProps, PropsWithChildren } from "react";
import { useForm } from "react-hook-form";
import { describe, expect, it, vi } from "vitest";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { OpenCodeFormFields } from "@/components/providers/forms/OpenCodeFormFields";
import { Form } from "@/components/ui/form";
import {
  buildVariantConfig,
  createStandardVariantConfig,
  extractVariantFields,
  fillStandardOpencodeVariants,
  hasAllStandardOpencodeVariants,
  isOpencodeVariantsMap,
  moveVariantKey,
  OPENCODE_STANDARD_VARIANT_LEVELS,
  parseIncludeInput,
  renameVariantKey,
  toggleOpencodeVariant,
} from "@/components/providers/forms/helpers/opencodeVariants";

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

  it("creates package-appropriate defaults for OpenAI, Anthropic, and Google", () => {
    expect(createStandardVariantConfig("max", "@ai-sdk/openai")).toEqual({
      reasoningEffort: "max",
      reasoningSummary: "auto",
      include: ["reasoning.encrypted_content"],
    });
    expect(createStandardVariantConfig("high", "@ai-sdk/anthropic")).toEqual({
      effort: "high",
    });
    expect(createStandardVariantConfig("medium", "@ai-sdk/google")).toEqual({
      thinkingConfig: { includeThoughts: true, thinkingLevel: "medium" },
    });
  });

  it("fills the 7 standard levels in canonical order while preserving existing customizations", () => {
    const filled = fillStandardOpencodeVariants(
      {
        max: { reasoningEffort: "max", textVerbosity: "high" },
        custom: { effort: "custom" },
        none: { disabled: true },
      },
      "@ai-sdk/openai",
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
    expect(hasAllStandardOpencodeVariants(filled)).toBe(true);
  });

  it("toggles levels in canonical order and removes variants when the last level is unchecked", () => {
    const first = toggleOpencodeVariant(undefined, "high", "@ai-sdk/openai");
    expect(Object.keys(first!)).toEqual(["high"]);

    const second = toggleOpencodeVariant(first, "low", "@ai-sdk/openai");
    expect(Object.keys(second!)).toEqual(["low", "high"]);

    const third = toggleOpencodeVariant(second, "high", "@ai-sdk/openai");
    expect(Object.keys(third!)).toEqual(["low"]);

    const cleared = toggleOpencodeVariant(third, "low", "@ai-sdk/openai");
    expect(cleared).toBeUndefined();
  });

  it("extracts and rebuilds fields losslessly including unknown keys and non-standard types", () => {
    const raw = {
      disabled: true,
      reasoningEffort: "high",
      reasoningSummary: "auto",
      include: ["reasoning.encrypted_content"],
      thinking: { type: "enabled", budgetTokens: 8000 },
    };
    const fields = extractVariantFields(raw);
    expect(fields).toEqual({
      disabled: true,
      reasoningEffort: "high",
      reasoningSummary: "auto",
      include: ["reasoning.encrypted_content"],
      extra: { thinking: { type: "enabled", budgetTokens: 8000 } },
    });
    expect(buildVariantConfig(fields)).toEqual(raw);

    // Non-matching structured field types stay in extra rather than being dropped.
    const exotic = { include: true, reasoningEffort: 42 };
    const exoticFields = extractVariantFields(exotic);
    expect(exoticFields.include).toBeUndefined();
    expect(exoticFields.reasoningEffort).toBe("");
    expect(exoticFields.extra).toEqual(exotic);
    expect(buildVariantConfig(exoticFields)).toEqual(exotic);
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

  it("toggles levels, fills all 7 standard levels, adds custom levels, reorders, and clears", () => {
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

    // Type a custom level name in the dropdown search input and add it
    const searchInput = screen.getByRole("textbox", {
      name: "Search or type a custom level...",
    });
    fireEvent.change(searchInput, { target: { value: "turbo" } });
    fireEvent.click(
      screen.getByRole("button", { name: 'Add custom level "turbo"' }),
    );
    const customModels = onModelsChange.mock.calls.at(-1)![0];
    expect(Object.keys(customModels["gpt-5"].variants)).toEqual(["turbo"]);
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
});

import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowLeft,
  ArrowUp,
  Ban,
  Check,
  ChevronDown,
  Plus,
  RotateCcw,
  Search,
  SlidersHorizontal,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { fieldClass } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { isPlainObject } from "@/lib/requestOverrides";
import { cn } from "@/lib/utils";
import { formatReasoningLevelsLabel } from "./shared/ReasoningLevelsPicker";
import {
  buildVariantConfig,
  createStandardVariantConfig,
  extractVariantFields,
  fillStandardOpencodeVariants,
  hasAllStandardOpencodeVariants,
  moveVariantKey,
  OPENCODE_DEFAULT_INCLUDE_ITEM,
  OPENCODE_EFFORT_OPTIONS,
  OPENCODE_PACKAGE_DEFAULT_VARIANTS,
  OPENCODE_STANDARD_VARIANT_LEVELS,
  OPENCODE_SUMMARY_OPTIONS,
  parseIncludeInput,
  renameVariantKey,
  toggleOpencodeVariant,
  type OpenCodeVariantConfig,
  type OpenCodeVariantsMap,
} from "./helpers/opencodeVariants";

const UNSET_VALUE = "__unset__";

interface OpenCodeVariantsEditorProps {
  modelKey: string;
  npm: string;
  variants?: OpenCodeVariantsMap;
  onChange: (variants: OpenCodeVariantsMap | undefined) => void;
  className?: string;
}

interface VariantDetailPaneProps {
  modelKey: string;
  variantKey: string;
  config: OpenCodeVariantConfig;
  onBack: () => void;
  onRename: (nextKey: string) => boolean;
  onUpdateConfig: (nextConfig: OpenCodeVariantConfig) => void;
  onRemove: () => void;
}

function VariantDetailPane({
  modelKey,
  variantKey,
  config,
  onBack,
  onRename,
  onUpdateConfig,
  onRemove,
}: VariantDetailPaneProps) {
  const { t } = useTranslation();
  const fields = useMemo(() => extractVariantFields(config), [config]);
  const extraKeys = Object.keys(fields.extra);
  const serializedExtra = useMemo(
    () => (extraKeys.length > 0 ? JSON.stringify(fields.extra, null, 2) : ""),
    [extraKeys.length, fields.extra],
  );

  const [idDraft, setIdDraft] = useState(variantKey);
  const [idError, setIdError] = useState<string | null>(null);
  const [includeDraft, setIncludeDraft] = useState(
    (fields.include ?? []).join(", "),
  );
  const [extraDraft, setExtraDraft] = useState(serializedExtra);
  const [extraError, setExtraError] = useState<string | null>(null);
  const isEditingExtraRef = useRef(false);

  useEffect(() => {
    setIdDraft(variantKey);
    setIdError(null);
  }, [variantKey]);

  useEffect(() => {
    setIncludeDraft((fields.include ?? []).join(", "));
  }, [fields.include]);

  useEffect(() => {
    if (!isEditingExtraRef.current) {
      setExtraDraft(serializedExtra);
      setExtraError(null);
    }
  }, [serializedExtra]);

  const effortOptions = useMemo(() => {
    const base: string[] = [...OPENCODE_EFFORT_OPTIONS];
    if (fields.reasoningEffort && !base.includes(fields.reasoningEffort)) {
      base.push(fields.reasoningEffort);
    }
    return base;
  }, [fields.reasoningEffort]);

  const summaryOptions = useMemo(() => {
    const base: string[] = [...OPENCODE_SUMMARY_OPTIONS];
    if (fields.reasoningSummary && !base.includes(fields.reasoningSummary)) {
      base.push(fields.reasoningSummary);
    }
    return base;
  }, [fields.reasoningSummary]);

  const hasEncryptedInclude = (fields.include ?? []).includes(
    OPENCODE_DEFAULT_INCLUDE_ITEM,
  );

  const commitFields = (patch: Partial<typeof fields>) => {
    onUpdateConfig(buildVariantConfig({ ...fields, ...patch }));
  };

  const commitRename = (rawValue: string) => {
    const trimmed = rawValue.trim();
    if (!trimmed) {
      setIdDraft(variantKey);
      setIdError(null);
      return;
    }
    if (trimmed === variantKey) {
      setIdError(null);
      return;
    }
    if (!onRename(trimmed)) {
      setIdError(
        t("opencode.variants.duplicateId", {
          defaultValue: "Variant ID already exists",
        }),
      );
      setIdDraft(variantKey);
      return;
    }
    setIdError(null);
  };

  const commitIncludeText = (rawValue: string) => {
    const parsed = parseIncludeInput(rawValue);
    setIncludeDraft((parsed ?? []).join(", "));
    commitFields({ include: parsed });
  };

  const toggleDefaultInclude = () => {
    const current = fields.include ?? [];
    const next = current.includes(OPENCODE_DEFAULT_INCLUDE_ITEM)
      ? current.filter((item) => item !== OPENCODE_DEFAULT_INCLUDE_ITEM)
      : [...current, OPENCODE_DEFAULT_INCLUDE_ITEM];
    const normalized = next.length > 0 ? next : undefined;
    setIncludeDraft((normalized ?? []).join(", "));
    commitFields({ include: normalized });
  };

  const handleExtraJsonChange = (rawValue: string) => {
    setExtraDraft(rawValue);
    const trimmed = rawValue.trim();
    if (!trimmed) {
      setExtraError(null);
      commitFields({ extra: {} });
      return;
    }
    try {
      const parsed = JSON.parse(trimmed);
      if (!isPlainObject(parsed)) {
        setExtraError(
          t("opencode.variants.extraJsonInvalid", {
            defaultValue: "Must be a valid JSON object",
          }),
        );
        return;
      }
      setExtraError(null);
      commitFields({ extra: parsed });
    } catch {
      setExtraError(
        t("opencode.variants.extraJsonInvalid", {
          defaultValue: "Must be a valid JSON object",
        }),
      );
    }
  };

  const baseId = `opencode-${modelKey}-variant-${variantKey}`;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center justify-between gap-2 border-b border-border px-2.5 py-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={onBack}
          className="-ml-1 h-7 gap-1 px-2 text-xs"
        >
          <ArrowLeft className="h-3.5 w-3.5" />
          <span>
            {t("opencode.variants.backToList", { defaultValue: "Back" })}
          </span>
        </Button>
        <span className="truncate font-mono text-xs font-medium text-fg-1">
          {variantKey}
        </span>
        <HoverTip
          content={t("opencode.variants.remove", {
            defaultValue: "Remove variant",
          })}
        >
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={onRemove}
            aria-label={t("opencode.variants.remove", {
              defaultValue: "Remove variant",
            })}
            className="h-7 w-7 shrink-0 text-fg-2 hover:text-destructive"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </Button>
        </HoverTip>
      </div>

      <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto p-3">
        <div className="space-y-1">
          <Label htmlFor={`${baseId}-id`} className="text-xs">
            {t("opencode.variants.idLabel", { defaultValue: "Variant ID" })}
          </Label>
          <ImeSafeInput
            id={`${baseId}-id`}
            value={idDraft}
            onValueChange={(value) => {
              setIdDraft(value);
              if (idError) setIdError(null);
            }}
            onKeyDown={(event) => {
              if (event.key !== "Enter") return;
              event.preventDefault();
              event.currentTarget.blur();
            }}
            onBlur={(event) => commitRename(event.currentTarget.value)}
            placeholder="max"
            className="h-8 font-mono text-xs"
          />
          {idError && (
            <p className="text-xs text-destructive" role="alert">
              {idError}
            </p>
          )}
        </div>

        <div className="flex items-center justify-between gap-2 rounded-md border border-border/60 px-2.5 py-2">
          <div className="flex items-center gap-1">
            <Label
              htmlFor={`${baseId}-disabled`}
              className="cursor-pointer text-xs"
            >
              {t("opencode.variants.disabledLabel", {
                defaultValue: "Mask / disable level",
              })}
            </Label>
            <HelpTip
              title={t("opencode.variants.disabledLabel", {
                defaultValue: "Mask / disable level",
              })}
            >
              {t("opencode.variants.disabledHint", {
                defaultValue:
                  'Writes {"disabled": true} to hide a built-in default level in OpenCode.',
              })}
            </HelpTip>
          </div>
          <Switch
            id={`${baseId}-disabled`}
            checked={fields.disabled}
            onCheckedChange={(checked) => commitFields({ disabled: checked })}
          />
        </div>

        <div
          className={cn(
            "grid grid-cols-2 gap-2",
            fields.disabled && "opacity-60",
          )}
        >
          <div className="space-y-1">
            <Label htmlFor={`${baseId}-effort`} className="font-mono text-xs">
              reasoningEffort
            </Label>
            <Select
              value={fields.reasoningEffort || UNSET_VALUE}
              onValueChange={(value) =>
                commitFields({
                  reasoningEffort: value === UNSET_VALUE ? "" : value,
                })
              }
            >
              <SelectTrigger
                id={`${baseId}-effort`}
                className="h-8 font-mono text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent className="z-[1100]">
                <SelectItem value={UNSET_VALUE}>
                  {t("opencode.variants.unset", { defaultValue: "Not set" })}
                </SelectItem>
                {effortOptions.map((option) => (
                  <SelectItem
                    key={option}
                    value={option}
                    className="font-mono text-xs"
                  >
                    {option}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-1">
            <Label htmlFor={`${baseId}-summary`} className="font-mono text-xs">
              reasoningSummary
            </Label>
            <Select
              value={fields.reasoningSummary || UNSET_VALUE}
              onValueChange={(value) =>
                commitFields({
                  reasoningSummary: value === UNSET_VALUE ? "" : value,
                })
              }
            >
              <SelectTrigger
                id={`${baseId}-summary`}
                className="h-8 font-mono text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent className="z-[1100]">
                <SelectItem value={UNSET_VALUE}>
                  {t("opencode.variants.unset", { defaultValue: "Not set" })}
                </SelectItem>
                {summaryOptions.map((option) => (
                  <SelectItem
                    key={option}
                    value={option}
                    className="font-mono text-xs"
                  >
                    {option}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>

        <div className={cn("space-y-1", fields.disabled && "opacity-60")}>
          <div className="flex flex-wrap items-center justify-between gap-1">
            <Label htmlFor={`${baseId}-include`} className="font-mono text-xs">
              include
            </Label>
            <Button
              type="button"
              variant={hasEncryptedInclude ? "secondary" : "outline"}
              size="sm"
              onClick={toggleDefaultInclude}
              className="h-6 gap-1 px-1.5 font-mono text-[11px]"
            >
              {hasEncryptedInclude ? (
                <Check className="h-3 w-3" />
              ) : (
                <Plus className="h-3 w-3" />
              )}
              {OPENCODE_DEFAULT_INCLUDE_ITEM}
            </Button>
          </div>
          <ImeSafeInput
            id={`${baseId}-include`}
            value={includeDraft}
            onValueChange={setIncludeDraft}
            onKeyDown={(event) => {
              if (event.key !== "Enter") return;
              event.preventDefault();
              event.currentTarget.blur();
            }}
            onBlur={(event) => commitIncludeText(event.currentTarget.value)}
            placeholder={OPENCODE_DEFAULT_INCLUDE_ITEM}
            className="h-8 font-mono text-xs"
          />
        </div>

        <div className="space-y-1">
          <Label htmlFor={`${baseId}-extra`} className="text-xs">
            {t("opencode.variants.extraJsonLabel", {
              defaultValue: "Extra fields (JSON)",
            })}
          </Label>
          <Textarea
            id={`${baseId}-extra`}
            aria-label={t("opencode.variants.extraJsonLabel", {
              defaultValue: "Extra fields (JSON)",
            })}
            value={extraDraft}
            onFocus={() => {
              isEditingExtraRef.current = true;
            }}
            onBlur={() => {
              isEditingExtraRef.current = false;
              if (!extraError) {
                setExtraDraft(serializedExtra);
              }
            }}
            onChange={(event) => handleExtraJsonChange(event.target.value)}
            placeholder='{"textVerbosity": "medium"}'
            rows={3}
            className="font-mono text-xs"
          />
          {extraError && (
            <p className="text-xs text-destructive" role="alert">
              {extraError}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

function summarizeVariant(config: OpenCodeVariantConfig): string {
  const fields = extractVariantFields(config);
  const parts: string[] = [];
  if (fields.reasoningEffort) parts.push(fields.reasoningEffort);
  if (fields.reasoningSummary) parts.push(fields.reasoningSummary);
  const extraKeys = Object.keys(fields.extra);
  if (extraKeys.length > 0) {
    parts.push(
      extraKeys.length === 1
        ? extraKeys[0]
        : `${extraKeys[0]} +${extraKeys.length - 1}`,
    );
  }
  return parts.join(" · ");
}

export function OpenCodeVariantsEditor({
  modelKey,
  npm,
  variants,
  onChange,
  className,
}: OpenCodeVariantsEditorProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [editingKey, setEditingKey] = useState<string | null>(null);

  const currentMap = useMemo(() => variants ?? {}, [variants]);
  const entries = useMemo(() => Object.entries(currentMap), [currentMap]);
  const configuredKeys = useMemo(() => entries.map(([key]) => key), [entries]);
  const allStandardPresent = hasAllStandardOpencodeVariants(variants);
  const packageDefaults = OPENCODE_PACKAGE_DEFAULT_VARIANTS[npm];

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      setSearch("");
      setEditingKey(null);
    }
  };

  // Keep canonical slot stability when standard keys are in ascending order;
  // once custom-reordered, list configured keys first in exact saved order.
  const orderedOptions = useMemo(() => {
    const standardOrder = OPENCODE_STANDARD_VARIANT_LEVELS as readonly string[];
    const standardSelectedPositions = configuredKeys
      .filter((key) => standardOrder.includes(key))
      .map((key) => standardOrder.indexOf(key));
    const isCanonical = standardSelectedPositions.every(
      (pos, idx) => idx === 0 || pos > standardSelectedPositions[idx - 1],
    );

    if (isCanonical) {
      const customKeys = configuredKeys.filter(
        (key) => !standardOrder.includes(key),
      );
      return [...standardOrder, ...customKeys];
    }
    const unselectedStandard = standardOrder.filter(
      (level) => !Object.prototype.hasOwnProperty.call(currentMap, level),
    );
    return [...configuredKeys, ...unselectedStandard];
  }, [configuredKeys, currentMap]);

  const normalizedSearch = search.trim();
  const filteredOptions = useMemo(() => {
    if (!normalizedSearch) return orderedOptions;
    const needle = normalizedSearch.toLowerCase();
    return orderedOptions.filter((level) =>
      level.toLowerCase().includes(needle),
    );
  }, [normalizedSearch, orderedOptions]);

  const canCreateCustom =
    normalizedSearch.length > 0 &&
    !orderedOptions.some((level) => level === normalizedSearch);

  const enabledKeys = useMemo(
    () =>
      entries.filter(([, cfg]) => cfg.disabled !== true).map(([key]) => key),
    [entries],
  );
  const disabledKeys = useMemo(
    () =>
      entries.filter(([, cfg]) => cfg.disabled === true).map(([key]) => key),
    [entries],
  );

  const triggerLabel = useMemo(() => {
    if (entries.length === 0) {
      return t("codexConfig.reasoningLevelsNotSet", {
        defaultValue: "Not set",
      });
    }
    if (enabledKeys.length === 0) {
      return t("opencode.variants.disabledOnlySummary", {
        levels: disabledKeys.join(", "),
        defaultValue: "{{levels}} (disabled)",
      });
    }
    return formatReasoningLevelsLabel(enabledKeys);
  }, [disabledKeys, enabledKeys, entries.length, t]);

  const triggerTip = useMemo(() => {
    if (entries.length === 0) {
      if (!packageDefaults) return undefined;
      return t("opencode.variants.packageDefaults", {
        pkg: npm,
        levels: formatReasoningLevelsLabel([...packageDefaults]),
        defaultValue: "Package defaults ({{pkg}}): {{levels}}",
      });
    }
    return (
      <>
        {enabledKeys.length > 0 && <div>{enabledKeys.join(", ")}</div>}
        {disabledKeys.length > 0 && (
          <div>
            {t("opencode.variants.disabledTooltip", {
              levels: disabledKeys.join(", "),
              defaultValue: "Disabled: {{levels}}",
            })}
          </div>
        )}
      </>
    );
  }, [disabledKeys, enabledKeys, entries.length, npm, packageDefaults, t]);

  const handleToggleLevel = (level: string) => {
    onChange(toggleOpencodeVariant(variants, level, npm));
  };

  const handleCreateCustom = () => {
    if (!canCreateCustom) return;
    const key = normalizedSearch;
    onChange({
      ...currentMap,
      [key]: createStandardVariantConfig(key, npm),
    });
    setSearch("");
    setEditingKey(key);
  };

  const handleMove = (key: string, direction: -1 | 1) => {
    const moved = moveVariantKey(currentMap, key, direction);
    if (moved) onChange(moved);
  };

  const handleRename = (oldKey: string, newKey: string): boolean => {
    const renamed = renameVariantKey(currentMap, oldKey, newKey);
    if (!renamed) return false;
    onChange(renamed);
    setEditingKey(newKey.trim());
    return true;
  };

  const handleUpdateConfig = (
    targetKey: string,
    nextConfig: OpenCodeVariantConfig,
  ) => {
    const next: OpenCodeVariantsMap = {};
    for (const [key, value] of entries) {
      next[key] = key === targetKey ? nextConfig : value;
    }
    onChange(next);
  };

  const handleRemove = (targetKey: string) => {
    const next: OpenCodeVariantsMap = {};
    for (const [key, value] of entries) {
      if (key !== targetKey) next[key] = value;
    }
    setEditingKey(null);
    onChange(Object.keys(next).length > 0 ? next : undefined);
  };

  const triggerId = `opencode-${modelKey}-variants`;
  const activeEditingConfig =
    editingKey && Object.prototype.hasOwnProperty.call(currentMap, editingKey)
      ? currentMap[editingKey]
      : null;

  return (
    <div className={cn("space-y-2 sm:col-span-2", className)}>
      <div className="flex items-center gap-1">
        <Label htmlFor={triggerId}>
          {t("opencode.variants.title", {
            defaultValue: "Reasoning Variants",
          })}
        </Label>
        <HelpTip
          title={t("opencode.variants.title", {
            defaultValue: "Reasoning Variants",
          })}
        >
          {t("opencode.variants.hint", {
            defaultValue:
              "Custom variants replace the SDK package's default levels and are saved in declaration order.",
          })}
        </HelpTip>
      </div>

      <Popover modal open={open} onOpenChange={handleOpenChange}>
        <HoverTip content={triggerTip}>
          <PopoverTrigger asChild>
            <button
              id={triggerId}
              type="button"
              role="combobox"
              aria-expanded={open}
              aria-label={t("opencode.variants.title", {
                defaultValue: "Reasoning Variants",
              })}
              className={cn(
                fieldClass,
                "flex h-8 w-full items-center justify-between gap-2 whitespace-nowrap text-start data-[state=open]:border-ring data-[state=open]:ring-[3px] data-[state=open]:ring-ring/20",
              )}
            >
              <span
                className={cn("truncate", entries.length === 0 && "text-fg-3")}
              >
                {triggerLabel}
              </span>
              <ChevronDown className="h-4 w-4 shrink-0 opacity-50" />
            </button>
          </PopoverTrigger>
        </HoverTip>

        <PopoverContent
          side="bottom"
          align="start"
          sideOffset={6}
          avoidCollisions
          collisionPadding={8}
          className="z-[1000] flex max-h-[var(--radix-popover-content-available-height)] w-[var(--radix-popover-trigger-width)] min-w-72 flex-col border-border p-0"
        >
          {editingKey && activeEditingConfig ? (
            <VariantDetailPane
              modelKey={modelKey}
              variantKey={editingKey}
              config={activeEditingConfig}
              onBack={() => setEditingKey(null)}
              onRename={(nextKey) => handleRename(editingKey, nextKey)}
              onUpdateConfig={(nextConfig) =>
                handleUpdateConfig(editingKey, nextConfig)
              }
              onRemove={() => handleRemove(editingKey)}
            />
          ) : (
            <>
              {/* Search / add custom level */}
              <div className="flex items-center border-b border-border px-2.5">
                <Search className="mr-2 h-3.5 w-3.5 shrink-0 text-fg-3" />
                <input
                  type="text"
                  value={search}
                  onChange={(event) => setSearch(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Enter") return;
                    event.preventDefault();
                    if (canCreateCustom) {
                      handleCreateCustom();
                    }
                  }}
                  placeholder={t("opencode.variants.searchOrAdd", {
                    defaultValue: "Search or type a custom level...",
                  })}
                  aria-label={t("opencode.variants.searchOrAdd", {
                    defaultValue: "Search or type a custom level...",
                  })}
                  className="h-9 w-full bg-transparent text-xs text-fg-1 outline-none placeholder:text-fg-3"
                />
              </div>

              {/* Multi-select level list */}
              <div className="min-h-0 flex-1 overflow-y-auto p-1">
                {canCreateCustom && (
                  <button
                    type="button"
                    onClick={handleCreateCustom}
                    className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-fg-1 hover:bg-accent hover:text-accent-foreground"
                  >
                    <Plus className="h-3.5 w-3.5 shrink-0" />
                    <span className="truncate">
                      {t("opencode.variants.addCustom", {
                        level: normalizedSearch,
                        defaultValue: 'Add custom level "{{level}}"',
                      })}
                    </span>
                  </button>
                )}

                {filteredOptions.length === 0 && !canCreateCustom ? (
                  <p className="py-4 text-center text-xs text-fg-2">
                    {t("codexConfig.reasoningLevelsEmpty", {
                      defaultValue: "No levels",
                    })}
                  </p>
                ) : (
                  filteredOptions.map((level) => {
                    const isConfigured = Object.prototype.hasOwnProperty.call(
                      currentMap,
                      level,
                    );
                    const config = isConfigured ? currentMap[level] : undefined;
                    const isDisabled = config?.disabled === true;
                    const configIndex = isConfigured
                      ? configuredKeys.indexOf(level)
                      : -1;
                    const summary =
                      config && !isDisabled ? summarizeVariant(config) : "";
                    const isPackageDefault =
                      !isConfigured &&
                      entries.length === 0 &&
                      Boolean(packageDefaults?.includes(level));

                    return (
                      <div
                        key={level}
                        className="group flex items-center gap-1 rounded-sm pr-1 hover:bg-accent/60"
                      >
                        <button
                          type="button"
                          role="checkbox"
                          aria-checked={isConfigured}
                          onClick={() => handleToggleLevel(level)}
                          className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left text-xs"
                        >
                          {isDisabled ? (
                            <Ban className="h-3.5 w-3.5 shrink-0 text-fg-2" />
                          ) : (
                            <Check
                              className={cn(
                                "h-3.5 w-3.5 shrink-0",
                                isConfigured ? "opacity-100" : "opacity-0",
                              )}
                            />
                          )}
                          <span
                            className={cn(
                              "shrink-0 font-mono",
                              isDisabled && "text-fg-2 line-through",
                            )}
                          >
                            {level}
                          </span>
                          {isDisabled && (
                            <span className="rounded bg-muted px-1 py-0.5 text-[10px] text-fg-2">
                              {t("opencode.variants.disabledBadge", {
                                defaultValue: "Disabled",
                              })}
                            </span>
                          )}
                          {!isDisabled && summary && (
                            <span className="truncate font-mono text-[11px] text-fg-3">
                              {summary}
                            </span>
                          )}
                          {isPackageDefault && (
                            <span className="ml-auto rounded bg-muted/70 px-1 py-0.5 text-[10px] text-fg-3">
                              {t("opencode.variants.defaultTag", {
                                defaultValue: "Default",
                              })}
                            </span>
                          )}
                        </button>

                        {isConfigured && (
                          <div className="flex shrink-0 items-center gap-0.5">
                            {configuredKeys.length > 1 && (
                              <>
                                <button
                                  type="button"
                                  disabled={configIndex <= 0}
                                  onClick={() => handleMove(level, -1)}
                                  aria-label={t("opencode.variants.moveUp", {
                                    level,
                                    defaultValue: "Move {{level}} up",
                                  })}
                                  className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-muted hover:text-fg-1 disabled:opacity-30"
                                >
                                  <ArrowUp className="h-3 w-3" />
                                </button>
                                <button
                                  type="button"
                                  disabled={
                                    configIndex === configuredKeys.length - 1
                                  }
                                  onClick={() => handleMove(level, 1)}
                                  aria-label={t("opencode.variants.moveDown", {
                                    level,
                                    defaultValue: "Move {{level}} down",
                                  })}
                                  className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-muted hover:text-fg-1 disabled:opacity-30"
                                >
                                  <ArrowDown className="h-3 w-3" />
                                </button>
                              </>
                            )}
                            <HoverTip
                              content={t("opencode.variants.editParams", {
                                level,
                                defaultValue: "Edit {{level}} parameters",
                              })}
                            >
                              <button
                                type="button"
                                onClick={() => setEditingKey(level)}
                                aria-label={t("opencode.variants.editParams", {
                                  level,
                                  defaultValue: "Edit {{level}} parameters",
                                })}
                                className="flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-muted hover:text-fg-1"
                              >
                                <SlidersHorizontal className="h-3 w-3" />
                              </button>
                            </HoverTip>
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>

              {/* Footer: Fill 7 levels, Clear, and package defaults reference */}
              <div className="shrink-0 space-y-1.5 border-t border-border p-2">
                <div className="flex items-center justify-between gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      onChange(fillStandardOpencodeVariants(variants, npm))
                    }
                    disabled={allStandardPresent}
                    className="h-7 gap-1 px-2 text-xs"
                  >
                    <Sparkles className="h-3 w-3" />
                    {t("opencode.variants.fillStandard", {
                      defaultValue: "Fill 7 levels",
                    })}
                  </Button>
                  {entries.length > 0 && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => onChange(undefined)}
                      className="h-7 gap-1 px-2 text-xs text-fg-2 hover:text-destructive"
                    >
                      <RotateCcw className="h-3 w-3" />
                      {t("opencode.variants.clear", { defaultValue: "Clear" })}
                    </Button>
                  )}
                </div>
                {packageDefaults && (
                  <p className="truncate text-[11px] text-fg-3">
                    {t("opencode.variants.packageDefaults", {
                      pkg: npm,
                      levels: formatReasoningLevelsLabel([...packageDefaults]),
                      defaultValue: "Package defaults ({{pkg}}): {{levels}}",
                    })}
                  </p>
                )}
              </div>
            </>
          )}
        </PopoverContent>
      </Popover>
    </div>
  );
}

import {
  type MutableRefObject,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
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
  canMoveVariantKey,
  extractVariantFields,
  fillStandardOpencodeVariants,
  getOpencodeVariantProfile,
  hasAllPresetOpencodeVariants,
  isCanonicalVariantOrder,
  moveVariantKey,
  OPENCODE_DEFAULT_INCLUDE_ITEM,
  OPENCODE_EFFORT_OPTIONS,
  OPENCODE_SUMMARY_OPTIONS,
  parseIncludeInput,
  patchVariantConfig,
  renameVariantKey,
  toggleOpencodeVariant,
  type OpenCodeVariantConfig,
  type OpenCodeVariantsMap,
  type VariantFieldPatch,
} from "./helpers/opencodeVariants";

const UNSET_VALUE = "__unset__";

interface OpenCodeVariantsEditorProps {
  modelKey: string;
  npm: string;
  variants?: OpenCodeVariantsMap;
  onChange: (variants: OpenCodeVariantsMap | undefined) => void;
  onRenameVariant?: (oldKey: string, newKey: string) => void;
  className?: string;
}

interface VariantDraftCommit {
  nextKey?: string;
  nextConfig?: OpenCodeVariantConfig;
}

interface VariantDetailPaneProps {
  modelKey: string;
  variantKey: string;
  config: OpenCodeVariantConfig;
  flushRef: MutableRefObject<(() => boolean) | null>;
  onBack: () => void;
  onRename: (nextKey: string) => boolean;
  onUpdateConfig: (nextConfig: OpenCodeVariantConfig) => void;
  onCommitDrafts: (draft: VariantDraftCommit) => boolean;
  onRemove: () => void;
}

function VariantDetailPane({
  modelKey,
  variantKey,
  config,
  flushRef,
  onBack,
  onRename,
  onUpdateConfig,
  onCommitDrafts,
  onRemove,
}: VariantDetailPaneProps) {
  const { t } = useTranslation();
  const fields = useMemo(() => extractVariantFields(config), [config]);
  const extraKeys = Object.keys(fields.extra);
  const serializedExtra = useMemo(
    () => (extraKeys.length > 0 ? JSON.stringify(fields.extra, null, 2) : ""),
    [extraKeys.length, fields.extra],
  );
  const committedIncludeText = useMemo(
    () => (fields.include ?? []).join(", "),
    [fields.include],
  );

  const [idDraft, setIdDraft] = useState(variantKey);
  const [idError, setIdError] = useState<string | null>(null);
  const [includeDraft, setIncludeDraft] = useState(committedIncludeText);
  const [extraDraft, setExtraDraft] = useState(serializedExtra);
  const [extraError, setExtraError] = useState<string | null>(null);
  const isEditingExtraRef = useRef(false);
  const idInputRef = useRef<HTMLInputElement>(null);
  const includeInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setIdDraft(variantKey);
    setIdError(null);
  }, [variantKey]);

  useEffect(() => {
    setIncludeDraft(committedIncludeText);
  }, [committedIncludeText]);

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

  const commitFields = (patch: VariantFieldPatch) => {
    onUpdateConfig(patchVariantConfig(config, patch));
  };

  const commitRename = (rawValue: string): boolean => {
    const trimmed = rawValue.trim();
    if (!trimmed) {
      setIdDraft(variantKey);
      setIdError(null);
      return true;
    }
    if (trimmed === variantKey) {
      setIdError(null);
      return true;
    }
    if (!onRename(trimmed)) {
      setIdError(
        t("opencode.variants.duplicateId", {
          defaultValue: "Variant ID already exists",
        }),
      );
      setIdDraft(variantKey);
      return false;
    }
    setIdError(null);
    return true;
  };

  const commitIncludeText = (rawValue: string) => {
    if (rawValue === committedIncludeText) return;
    const parsed = parseIncludeInput(rawValue);
    const normalizedText = (parsed ?? []).join(", ");
    setIncludeDraft(normalizedText);
    if (normalizedText !== committedIncludeText) {
      commitFields({ include: parsed });
    }
  };

  // Commit pending ID / include edits atomically before the detail pane unmounts
  // (e.g. clicking outside the popover or pressing Back without blurring first).
  flushRef.current = () => {
    const rawId = idInputRef.current?.value ?? idDraft;
    const rawInclude = includeInputRef.current?.value ?? includeDraft;
    const trimmedId = rawId.trim();
    const parsedInclude = parseIncludeInput(rawInclude);
    const normalizedIncludeText = (parsedInclude ?? []).join(", ");

    const nextKey =
      trimmedId && trimmedId !== variantKey ? trimmedId : undefined;
    const nextConfig =
      rawInclude !== committedIncludeText &&
      normalizedIncludeText !== committedIncludeText
        ? patchVariantConfig(config, { include: parsedInclude })
        : undefined;

    if (!nextKey && !nextConfig) {
      return true;
    }
    const accepted = onCommitDrafts({ nextKey, nextConfig });
    if (!accepted && nextKey) {
      setIdError(
        t("opencode.variants.duplicateId", {
          defaultValue: "Variant ID already exists",
        }),
      );
      setIdDraft(variantKey);
      return false;
    }
    return true;
  };

  useEffect(() => {
    return () => {
      flushRef.current = null;
    };
  }, [flushRef]);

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
          onClick={() => {
            if (flushRef.current?.() !== false) {
              onBack();
            }
          }}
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
            ref={idInputRef}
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
                  'Writes {"disabled": true}. Hides a built-in default level in OpenCode v1; OpenCode v2 ignores this field when reading V1 configs.',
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
            ref={includeInputRef}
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
  onRenameVariant,
  className,
}: OpenCodeVariantsEditorProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const detailFlushRef = useRef<(() => boolean) | null>(null);

  const profile = useMemo(
    () => getOpencodeVariantProfile(npm, modelKey),
    [modelKey, npm],
  );
  const { presetLevels, packageDefaults } = profile;

  const currentMap = useMemo(() => variants ?? {}, [variants]);
  const entries = useMemo(() => Object.entries(currentMap), [currentMap]);
  const configuredKeys = useMemo(() => entries.map(([key]) => key), [entries]);
  const allPresetsPresent = hasAllPresetOpencodeVariants(
    variants,
    presetLevels,
  );

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) {
      // Commit pending Variant ID / include drafts before unmounting the detail view.
      detailFlushRef.current?.();
      setSearch("");
      setEditingKey(null);
    }
    setOpen(nextOpen);
  };

  // Use fixed preset slots only when preset keys are ascending AND all custom
  // keys sit strictly after preset keys; otherwise show exact saved order first.
  const orderedOptions = useMemo(() => {
    if (isCanonicalVariantOrder(configuredKeys, presetLevels)) {
      const customKeys = configuredKeys.filter(
        (key) => !presetLevels.includes(key),
      );
      return [...presetLevels, ...customKeys];
    }
    const unselectedPresets = presetLevels.filter(
      (level) => !Object.prototype.hasOwnProperty.call(currentMap, level),
    );
    return [...configuredKeys, ...unselectedPresets];
  }, [configuredKeys, currentMap, presetLevels]);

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
    onChange(toggleOpencodeVariant(variants, level, npm, modelKey));
  };

  const handleCreateCustom = () => {
    if (!canCreateCustom) return;
    const key = normalizedSearch;
    onChange({
      ...currentMap,
      [key]: profile.createConfig(key),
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
    const trimmed = newKey.trim();
    onChange(renamed);
    onRenameVariant?.(oldKey, trimmed);
    setEditingKey(trimmed);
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

  const handleCommitDrafts = (
    oldKey: string,
    draft: VariantDraftCommit,
  ): boolean => {
    const trimmedKey = draft.nextKey?.trim();
    const wantsRename = Boolean(trimmedKey && trimmedKey !== oldKey);
    if (
      wantsRename &&
      trimmedKey &&
      Object.prototype.hasOwnProperty.call(currentMap, trimmedKey)
    ) {
      if (draft.nextConfig) {
        handleUpdateConfig(oldKey, draft.nextConfig);
      }
      return false;
    }
    if (!wantsRename && !draft.nextConfig) return true;

    const next: OpenCodeVariantsMap = {};
    for (const [key, value] of entries) {
      if (key === oldKey) {
        next[wantsRename && trimmedKey ? trimmedKey : key] =
          draft.nextConfig ?? value;
      } else {
        next[key] = value;
      }
    }
    onChange(next);
    if (wantsRename && trimmedKey) {
      onRenameVariant?.(oldKey, trimmedKey);
      setEditingKey(trimmedKey);
    }
    return true;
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
              "Saved in declaration order. OpenCode v1 merges these with built-in default levels; v2 replaces default levels with this list.",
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
              flushRef={detailFlushRef}
              onBack={() => setEditingKey(null)}
              onRename={(nextKey) => handleRename(editingKey, nextKey)}
              onUpdateConfig={(nextConfig) =>
                handleUpdateConfig(editingKey, nextConfig)
              }
              onCommitDrafts={(draft) => handleCommitDrafts(editingKey, draft)}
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
                    const atTop = configIndex <= 0;
                    const atBottom = configIndex === configuredKeys.length - 1;
                    const canMoveUp =
                      isConfigured &&
                      !atTop &&
                      canMoveVariantKey(currentMap, level, -1);
                    const canMoveDown =
                      isConfigured &&
                      !atBottom &&
                      canMoveVariantKey(currentMap, level, 1);
                    const moveUpBlockedByNumericOrder =
                      isConfigured && !atTop && !canMoveUp;
                    const moveDownBlockedByNumericOrder =
                      isConfigured && !atBottom && !canMoveDown;
                    const numericOrderFixedReason = t(
                      "opencode.variants.numericOrderFixed",
                      {
                        defaultValue:
                          "Non-negative integer level names are fixed first in ascending numeric order by JSON object rules",
                      },
                    );
                    const moveUpButton = (
                      <button
                        type="button"
                        disabled={!canMoveUp}
                        onClick={() => handleMove(level, -1)}
                        aria-label={t("opencode.variants.moveUp", {
                          level,
                          defaultValue: "Move {{level}} up",
                        })}
                        title={
                          moveUpBlockedByNumericOrder
                            ? numericOrderFixedReason
                            : undefined
                        }
                        className={cn(
                          "flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-muted hover:text-fg-1 disabled:opacity-30",
                          moveUpBlockedByNumericOrder && "pointer-events-none",
                        )}
                      >
                        <ArrowUp className="h-3 w-3" />
                      </button>
                    );
                    const moveDownButton = (
                      <button
                        type="button"
                        disabled={!canMoveDown}
                        onClick={() => handleMove(level, 1)}
                        aria-label={t("opencode.variants.moveDown", {
                          level,
                          defaultValue: "Move {{level}} down",
                        })}
                        title={
                          moveDownBlockedByNumericOrder
                            ? numericOrderFixedReason
                            : undefined
                        }
                        className={cn(
                          "flex h-6 w-6 items-center justify-center rounded text-fg-2 hover:bg-muted hover:text-fg-1 disabled:opacity-30",
                          moveDownBlockedByNumericOrder &&
                            "pointer-events-none",
                        )}
                      >
                        <ArrowDown className="h-3 w-3" />
                      </button>
                    );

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
                                {moveUpBlockedByNumericOrder ? (
                                  <HoverTip content={numericOrderFixedReason}>
                                    <span className="inline-flex">
                                      {moveUpButton}
                                    </span>
                                  </HoverTip>
                                ) : (
                                  moveUpButton
                                )}
                                {moveDownBlockedByNumericOrder ? (
                                  <HoverTip content={numericOrderFixedReason}>
                                    <span className="inline-flex">
                                      {moveDownButton}
                                    </span>
                                  </HoverTip>
                                ) : (
                                  moveDownButton
                                )}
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

              {/* Footer: Fill preset levels, Clear, and package defaults reference */}
              {(presetLevels.length > 0 ||
                entries.length > 0 ||
                packageDefaults) && (
                <div className="shrink-0 space-y-1.5 border-t border-border p-2">
                  {(presetLevels.length > 0 || entries.length > 0) && (
                    <div className="flex items-center justify-between gap-1.5">
                      {presetLevels.length > 0 ? (
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() =>
                            onChange(
                              fillStandardOpencodeVariants(
                                variants,
                                npm,
                                modelKey,
                              ),
                            )
                          }
                          disabled={allPresetsPresent}
                          className="h-7 gap-1 px-2 text-xs"
                        >
                          <Sparkles className="h-3 w-3" />
                          {t("opencode.variants.fillStandard", {
                            count: presetLevels.length,
                            defaultValue: "Fill {{count}} levels",
                          })}
                        </Button>
                      ) : (
                        <span />
                      )}
                      {entries.length > 0 && (
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          onClick={() => onChange(undefined)}
                          className="h-7 gap-1 px-2 text-xs text-fg-2 hover:text-destructive"
                        >
                          <RotateCcw className="h-3 w-3" />
                          {t("opencode.variants.clear", {
                            defaultValue: "Clear",
                          })}
                        </Button>
                      )}
                    </div>
                  )}
                  {packageDefaults && (
                    <p className="truncate text-[11px] text-fg-3">
                      {t("opencode.variants.packageDefaults", {
                        pkg: npm,
                        levels: formatReasoningLevelsLabel([
                          ...packageDefaults,
                        ]),
                        defaultValue: "Package defaults ({{pkg}}): {{levels}}",
                      })}
                    </p>
                  )}
                </div>
              )}
            </>
          )}
        </PopoverContent>
      </Popover>
    </div>
  );
}

import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronUp,
  CircleAlert,
  Pencil,
  Plus,
  RotateCcw,
  Save,
  Trash2,
} from "lucide-react";
import { toast } from "@/lib/toast";
import {
  settingsApi,
  type PrivacyBuiltinCategory,
  type PrivacyBuiltinOverride,
  type PrivacyBuiltinRuleInfo,
  type PrivacyCustomRule,
  type PrivacyFilterConfig,
  type PrivacyFilterPreviewResult,
  type PrivacyRuleMatchType,
  type PrivacyRuleValidationError,
} from "@/lib/api/settings";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button, IconButton } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { PageTabs } from "@/components/ui/page-tabs";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";

type EditorTab = "custom" | "builtin";
type BuiltinCategoryFilter = "all" | PrivacyBuiltinCategory;
type BuiltinStatusFilter = "all" | "modified";

const BUILTIN_I18N_KEYS: Record<
  string,
  | "email"
  | "phone"
  | "idCard"
  | "bankCard"
  | "ip"
  | "contextSecret"
  | "highEntropy"
> = {
  "pii:email": "email",
  "pii:phone": "phone",
  "pii:id_card": "idCard",
  "pii:bank_card": "bankCard",
  "pii:ip": "ip",
  "secret:context-secret": "contextSecret",
  "secret:high-entropy": "highEntropy",
};

const PLACEHOLDER_KEYS: Record<
  string,
  "email" | "phone" | "idCard" | "bankCard" | "ip" | "secret" | "custom"
> = {
  email: "email",
  phone: "phone",
  idCard: "idCard",
  bankCard: "bankCard",
  ip: "ip",
  secret: "secret",
  custom: "custom",
};

function createCustomRuleId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return `custom-${crypto.randomUUID()}`;
  }
  return `custom-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}

function normalizeDraftOverrides(
  overrides: Record<string, PrivacyBuiltinOverride>,
): Record<string, PrivacyBuiltinOverride> {
  const normalized: Record<string, PrivacyBuiltinOverride> = {};
  for (const [id, ov] of Object.entries(overrides)) {
    const next: PrivacyBuiltinOverride = {};
    if (ov.enabled === false) {
      next.enabled = false;
    }
    if (ov.replacement !== undefined && ov.replacement.trim().length > 0) {
      next.replacement = ov.replacement;
    }
    if (Object.keys(next).length > 0) {
      normalized[id] = next;
    }
  }
  return normalized;
}

function cloneCustomRules(rules?: PrivacyCustomRule[]): PrivacyCustomRule[] {
  return (rules ?? []).map((rule) => ({ ...rule }));
}

function cloneBuiltinOverrides(
  overrides?: Record<string, PrivacyBuiltinOverride>,
): Record<string, PrivacyBuiltinOverride> {
  const next: Record<string, PrivacyBuiltinOverride> = {};
  for (const [id, ov] of Object.entries(overrides ?? {})) {
    next[id] = { ...ov };
  }
  return next;
}

function serializeRulesState(
  customRules: PrivacyCustomRule[],
  builtinOverrides: Record<string, PrivacyBuiltinOverride>,
): string {
  const sortedKeys = Object.keys(builtinOverrides).sort();
  const sortedOverrides: Record<string, PrivacyBuiltinOverride> = {};
  for (const key of sortedKeys) {
    sortedOverrides[key] = builtinOverrides[key];
  }
  return JSON.stringify({ customRules, builtinOverrides: sortedOverrides });
}

interface PrivacyFilterRulesModalProps {
  isOpen: boolean;
  config: PrivacyFilterConfig;
  onClose: () => void;
  onSaved: (config: PrivacyFilterConfig) => void;
}

export function PrivacyFilterRulesModal({
  isOpen,
  config,
  onClose,
  onSaved,
}: PrivacyFilterRulesModalProps) {
  const { t, i18n } = useTranslation();
  const currentLanguage = i18n?.language;
  const baseId = useId();

  const [activeTab, setActiveTab] = useState<EditorTab>("custom");
  const [builtinRules, setBuiltinRules] = useState<PrivacyBuiltinRuleInfo[]>(
    [],
  );
  const [loadingBuiltins, setLoadingBuiltins] = useState(false);

  const [draftCustomRules, setDraftCustomRules] = useState<PrivacyCustomRule[]>(
    () => cloneCustomRules(config.customRules),
  );
  const [draftOverrides, setDraftOverrides] = useState<
    Record<string, PrivacyBuiltinOverride>
  >(() => cloneBuiltinOverrides(config.builtinOverrides));
  const [initialSnapshot, setInitialSnapshot] = useState(() =>
    serializeRulesState(
      cloneCustomRules(config.customRules),
      normalizeDraftOverrides(cloneBuiltinOverrides(config.builtinOverrides)),
    ),
  );

  const [searchQuery, setSearchQuery] = useState("");
  const [categoryFilter, setCategoryFilter] =
    useState<BuiltinCategoryFilter>("all");
  const [statusFilter, setStatusFilter] = useState<BuiltinStatusFilter>("all");
  const [expandedRuleId, setExpandedRuleId] = useState<string | null>(null);

  const [sampleText, setSampleText] = useState("");
  const [previewResult, setPreviewResult] =
    useState<PrivacyFilterPreviewResult>({
      redacted: "",
      count: 0,
      errors: [],
    });
  const [previewBusy, setPreviewBusy] = useState(false);

  const [attemptedSave, setAttemptedSave] = useState(false);
  const [saving, setSaving] = useState(false);
  const [showDiscardConfirm, setShowDiscardConfirm] = useState(false);
  const prevIsOpenRef = useRef(isOpen);
  const previewSeqRef = useRef(0);

  const normalizedOverrides = useMemo(
    () => normalizeDraftOverrides(draftOverrides),
    [draftOverrides],
  );

  useEffect(() => {
    const justOpened = isOpen && !prevIsOpenRef.current;
    prevIsOpenRef.current = isOpen;
    if (!justOpened) return;

    const nextCustom = cloneCustomRules(config.customRules);
    const nextOverrides = cloneBuiltinOverrides(config.builtinOverrides);
    setDraftCustomRules(nextCustom);
    setDraftOverrides(nextOverrides);
    setInitialSnapshot(
      serializeRulesState(nextCustom, normalizeDraftOverrides(nextOverrides)),
    );
    setAttemptedSave(false);
    setShowDiscardConfirm(false);
    setExpandedRuleId(null);
    setSearchQuery("");
    setCategoryFilter("all");
    setStatusFilter("all");
  }, [isOpen, config.customRules, config.builtinOverrides]);

  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    setLoadingBuiltins(true);
    settingsApi
      .getPrivacyFilterBuiltinRules()
      .then((rules) => {
        if (!cancelled) {
          setBuiltinRules(rules);
        }
      })
      .catch((error) => {
        if (!cancelled) {
          console.error("Failed to load built-in privacy rules:", error);
          toast.error(String(error));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingBuiltins(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [isOpen]);

  const currentSnapshot = useMemo(
    () => serializeRulesState(draftCustomRules, normalizedOverrides),
    [draftCustomRules, normalizedOverrides],
  );
  const isDirty = isOpen && currentSnapshot !== initialSnapshot;

  const draftConfig = useMemo<PrivacyFilterConfig>(
    () => ({
      enabled: config.enabled,
      filterToolResults: config.filterToolResults,
      customRules: draftCustomRules,
      builtinOverrides: normalizedOverrides,
    }),
    [
      config.enabled,
      config.filterToolResults,
      draftCustomRules,
      normalizedOverrides,
    ],
  );

  // Debounced real-time validation & preview powered by the Rust filter engine
  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      const seq = ++previewSeqRef.current;
      setPreviewBusy(true);
      settingsApi
        .previewPrivacyFilter(draftConfig, sampleText, currentLanguage)
        .then((result) => {
          if (!cancelled && seq === previewSeqRef.current) {
            setPreviewResult(result);
          }
        })
        .catch((error) => {
          if (!cancelled && seq === previewSeqRef.current) {
            console.error("Failed to preview privacy filter:", error);
          }
        })
        .finally(() => {
          if (!cancelled && seq === previewSeqRef.current) {
            setPreviewBusy(false);
          }
        });
    }, 180);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [isOpen, draftConfig, sampleText, currentLanguage]);

  const formatValidationError = useCallback(
    (err: PrivacyRuleValidationError): string => {
      switch (err.code) {
        case "emptyPattern":
          return t("settings.advanced.privacyFilter.editor.patternEmpty");
        case "regexMatchesEmpty":
          return t(
            "settings.advanced.privacyFilter.editor.errorRegexMatchesEmpty",
          );
        case "unknownBuiltinRule":
          return t(
            "settings.advanced.privacyFilter.editor.errorUnknownBuiltin",
          );
        case "invalidRegex":
        default:
          return t("settings.advanced.privacyFilter.editor.errorInvalidRegex", {
            detail: err.message,
          });
      }
    },
    [t],
  );

  const backendErrors = useMemo(() => {
    const map = new Map<string, string>();
    for (const err of previewResult.errors) {
      map.set(
        `${err.isBuiltin ? "builtin" : "custom"}:${err.ruleId}`,
        formatValidationError(err),
      );
    }
    return map;
  }, [previewResult.errors, formatValidationError]);

  const getCustomRuleError = (rule: PrivacyCustomRule): string | null => {
    if (rule.pattern.trim().length === 0) {
      return attemptedSave
        ? t("settings.advanced.privacyFilter.editor.patternEmpty")
        : null;
    }
    return backendErrors.get(`custom:${rule.id}`) ?? null;
  };

  const getBuiltinRuleError = (id: string): string | null => {
    return backendErrors.get(`builtin:${id}`) ?? null;
  };

  const modifiedBuiltinCount = Object.keys(normalizedOverrides).length;

  const defaultPlaceholderLabel = (placeholderKind: string): string => {
    const key = PLACEHOLDER_KEYS[placeholderKind] ?? "custom";
    return t(`settings.advanced.privacyFilter.placeholders.${key}`);
  };

  const localizedBuiltinText = useCallback(
    (rule: PrivacyBuiltinRuleInfo) => {
      const i18nKey = BUILTIN_I18N_KEYS[rule.id];
      if (!i18nKey) {
        return { name: rule.name, description: rule.description };
      }
      return {
        name: t(`settings.advanced.privacyFilter.builtinRules.${i18nKey}.name`),
        description: t(
          `settings.advanced.privacyFilter.builtinRules.${i18nKey}.description`,
        ),
      };
    },
    [t],
  );

  const filteredBuiltins = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return builtinRules.filter((rule) => {
      if (categoryFilter !== "all" && rule.category !== categoryFilter) {
        return false;
      }
      const isModified = Boolean(normalizedOverrides[rule.id]);
      if (statusFilter === "modified" && !isModified) {
        return false;
      }
      if (!q) return true;
      const { name, description } = localizedBuiltinText(rule);
      return (
        rule.id.toLowerCase().includes(q) ||
        rule.name.toLowerCase().includes(q) ||
        rule.description.toLowerCase().includes(q) ||
        name.toLowerCase().includes(q) ||
        description.toLowerCase().includes(q) ||
        rule.defaultPattern.toLowerCase().includes(q) ||
        rule.keywords.some((kw) => kw.toLowerCase().includes(q))
      );
    });
  }, [
    builtinRules,
    categoryFilter,
    statusFilter,
    searchQuery,
    normalizedOverrides,
    localizedBuiltinText,
  ]);

  const handleAddCustomRule = () => {
    const newRule: PrivacyCustomRule = {
      id: createCustomRuleId(),
      name: "",
      enabled: true,
      matchType: "keyword",
      pattern: "",
      caseInsensitive: false,
      replacement: "",
    };
    setDraftCustomRules((prev) => [...prev, newRule]);
    setActiveTab("custom");
  };

  const handleUpdateCustomRule = (
    id: string,
    patch: Partial<PrivacyCustomRule>,
  ) => {
    setDraftCustomRules((prev) =>
      prev.map((rule) => (rule.id === id ? { ...rule, ...patch } : rule)),
    );
  };

  const handleDeleteCustomRule = (id: string) => {
    setDraftCustomRules((prev) => prev.filter((rule) => rule.id !== id));
  };

  const handleUpdateBuiltinOverride = (
    id: string,
    patch: Partial<PrivacyBuiltinOverride>,
  ) => {
    setDraftOverrides((prev) => {
      const merged: PrivacyBuiltinOverride = { ...prev[id], ...patch };
      return { ...prev, [id]: merged };
    });
  };

  const handleResetBuiltinRule = (id: string) => {
    setDraftOverrides((prev) => {
      if (!(id in prev)) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
  };

  const handleResetAllBuiltins = () => {
    setDraftOverrides({});
    setStatusFilter("all");
  };

  const handleRequestClose = () => {
    if (saving) return;
    if (isDirty) {
      setShowDiscardConfirm(true);
      return;
    }
    onClose();
  };

  const handleSave = async () => {
    if (saving) return;
    setAttemptedSave(true);

    const emptyCustom = draftCustomRules.find(
      (rule) => rule.pattern.trim().length === 0,
    );
    if (emptyCustom) {
      setActiveTab("custom");
      return;
    }

    setSaving(true);
    const seq = ++previewSeqRef.current;
    try {
      const check = await settingsApi.previewPrivacyFilter(
        draftConfig,
        sampleText,
        currentLanguage,
      );
      if (seq === previewSeqRef.current) {
        setPreviewResult(check);
      }
      if (check.errors.length > 0) {
        const first = check.errors[0];
        setActiveTab(first.isBuiltin ? "builtin" : "custom");
        if (first.isBuiltin) {
          setExpandedRuleId(first.ruleId);
        }
        return;
      }

      await settingsApi.setPrivacyFilterConfig(draftConfig);
      onSaved(draftConfig);
      toast.success(t("settings.advanced.privacyFilter.editor.saveSuccess"));
      onClose();
    } catch (error) {
      console.error("Failed to save privacy filter rules:", error);
      toast.error(String(error));
    } finally {
      setSaving(false);
    }
  };

  const customPlaceholder = defaultPlaceholderLabel("custom");

  const tabItems = [
    {
      value: "custom" as EditorTab,
      label: (
        <span className="inline-flex items-center gap-1.5">
          <span>{t("settings.advanced.privacyFilter.editor.tabCustom")}</span>
          <span className="text-badge font-normal tabular-nums text-fg-3">
            {draftCustomRules.length}
          </span>
        </span>
      ),
    },
    {
      value: "builtin" as EditorTab,
      label: (
        <span className="inline-flex items-center gap-1.5">
          <span>{t("settings.advanced.privacyFilter.editor.tabBuiltin")}</span>
          <span className="text-badge font-normal tabular-nums text-fg-3">
            {builtinRules.length}
          </span>
          {modifiedBuiltinCount > 0 && (
            <span className="rounded-full bg-action-soft px-1.5 py-0.5 text-badge font-medium leading-none tabular-nums text-action-text">
              {modifiedBuiltinCount}
            </span>
          )}
        </span>
      ),
    },
  ];

  const categoryItems = [
    {
      value: "all" as BuiltinCategoryFilter,
      label: t("settings.advanced.privacyFilter.editor.categoryAll"),
    },
    {
      value: "pii" as BuiltinCategoryFilter,
      label: t("settings.advanced.privacyFilter.editor.categoryPii"),
    },
    {
      value: "secret" as BuiltinCategoryFilter,
      label: t("settings.advanced.privacyFilter.editor.categorySecret"),
    },
    {
      value: "gitleaks" as BuiltinCategoryFilter,
      label: t("settings.advanced.privacyFilter.editor.categoryGitleaks"),
    },
  ];

  const statusItems = [
    {
      value: "all" as BuiltinStatusFilter,
      label: t("settings.advanced.privacyFilter.editor.statusAll"),
    },
    {
      value: "modified" as BuiltinStatusFilter,
      label: t("settings.advanced.privacyFilter.editor.statusModified", {
        count: modifiedBuiltinCount,
      }),
    },
  ];

  return (
    <>
      <FullScreenPanel
        isOpen={isOpen}
        title={t("settings.advanced.privacyFilter.editor.title")}
        onClose={handleRequestClose}
        trackUnsavedChanges
        contentClassName="mx-auto max-w-[920px] space-y-5"
        footer={
          <>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              onClick={handleRequestClose}
              disabled={saving}
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              variant="solid"
              size="regular"
              onClick={() => void handleSave()}
              disabled={saving}
            >
              <Save aria-hidden="true" className="h-4 w-4" strokeWidth={1.75} />
              {saving ? t("common.saving") : t("common.save")}
            </Button>
          </>
        }
      >
        <PageTabs
          aria-label={t("settings.advanced.privacyFilter.editor.tabsLabel")}
          idPrefix={`${baseId}-tab`}
          value={activeTab}
          onValueChange={setActiveTab}
          items={tabItems}
          trailing={
            activeTab === "custom" ? (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                data-unsaved-edit
                onClick={handleAddCustomRule}
              >
                <Plus
                  aria-hidden="true"
                  className="h-3.5 w-3.5"
                  strokeWidth={1.75}
                />
                {t("settings.advanced.privacyFilter.editor.addRule")}
              </Button>
            ) : (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                data-unsaved-edit
                disabled={modifiedBuiltinCount === 0}
                onClick={handleResetAllBuiltins}
              >
                <RotateCcw
                  aria-hidden="true"
                  className="h-3.5 w-3.5"
                  strokeWidth={1.75}
                />
                {t("settings.advanced.privacyFilter.editor.resetAllBuiltin")}
              </Button>
            )
          }
        />

        {activeTab === "custom" ? (
          <div className="space-y-3">
            <p className="text-caption text-fg-2">
              {t("settings.advanced.privacyFilter.editor.customHint")}
            </p>

            {draftCustomRules.length === 0 ? (
              <div className="flex flex-col items-center justify-center gap-3 rounded-panel border border-dashed border-border bg-surface px-6 py-10 text-center">
                <p className="text-body font-medium text-fg-1">
                  {t("settings.advanced.privacyFilter.editor.emptyTitle")}
                </p>
                <p className="max-w-md text-caption text-fg-2">
                  {t("settings.advanced.privacyFilter.editor.emptyDescription")}
                </p>
                <Button
                  type="button"
                  variant="neutral"
                  size="compact"
                  data-unsaved-edit
                  onClick={handleAddCustomRule}
                >
                  <Plus
                    aria-hidden="true"
                    className="h-3.5 w-3.5"
                    strokeWidth={1.75}
                  />
                  {t("settings.advanced.privacyFilter.editor.addFirstRule")}
                </Button>
              </div>
            ) : (
              <div className="space-y-3">
                {draftCustomRules.map((rule, index) => {
                  const error = getCustomRuleError(rule);
                  const patternInputId = `${baseId}-custom-pattern-${rule.id}`;
                  const replacementInputId = `${baseId}-custom-replacement-${rule.id}`;
                  const nameInputId = `${baseId}-custom-name-${rule.id}`;
                  const caseId = `${baseId}-custom-case-${rule.id}`;
                  const errorId = `${baseId}-custom-error-${rule.id}`;

                  return (
                    <div
                      key={rule.id}
                      className={cn(
                        "space-y-3 rounded-panel border border-border bg-surface p-3.5 transition-colors",
                        !rule.enabled && "bg-subtle/40",
                      )}
                    >
                      <div className="flex flex-wrap items-center gap-2.5">
                        <Switch
                          size="sm"
                          checked={rule.enabled}
                          onCheckedChange={(checked) =>
                            handleUpdateCustomRule(rule.id, {
                              enabled: checked,
                            })
                          }
                          aria-label={t(
                            "settings.advanced.privacyFilter.editor.toggleCustomRule",
                            {
                              name: rule.name.trim() || `#${index + 1}`,
                            },
                          )}
                        />

                        <SegmentedControl<PrivacyRuleMatchType>
                          size="sm"
                          aria-label={t(
                            "settings.advanced.privacyFilter.editor.matchTypeLabel",
                          )}
                          value={rule.matchType}
                          onValueChange={(value) =>
                            handleUpdateCustomRule(rule.id, {
                              matchType: value,
                              ...(value === "regex"
                                ? { caseInsensitive: false }
                                : {}),
                            })
                          }
                          items={[
                            {
                              value: "keyword",
                              label: t(
                                "settings.advanced.privacyFilter.editor.matchKeyword",
                              ),
                            },
                            {
                              value: "regex",
                              label: t(
                                "settings.advanced.privacyFilter.editor.matchRegex",
                              ),
                            },
                          ]}
                        />

                        <Input
                          id={nameInputId}
                          aria-label={t(
                            "settings.advanced.privacyFilter.editor.ruleNameLabel",
                          )}
                          value={rule.name}
                          onChange={(event) =>
                            handleUpdateCustomRule(rule.id, {
                              name: event.target.value,
                            })
                          }
                          placeholder={t(
                            "settings.advanced.privacyFilter.editor.ruleNamePlaceholder",
                          )}
                          className="h-control-sm min-w-[160px] flex-1"
                        />

                        {rule.matchType === "keyword" ? (
                          <label
                            htmlFor={caseId}
                            className="inline-flex shrink-0 cursor-pointer select-none items-center gap-1.5 text-caption text-fg-2"
                          >
                            <Checkbox
                              id={caseId}
                              checked={rule.caseInsensitive}
                              onCheckedChange={(checked) =>
                                handleUpdateCustomRule(rule.id, {
                                  caseInsensitive: checked,
                                })
                              }
                            />
                            <span>
                              {t(
                                "settings.advanced.privacyFilter.editor.caseInsensitive",
                              )}
                            </span>
                          </label>
                        ) : (
                          <HelpTip
                            title={t(
                              "settings.advanced.privacyFilter.editor.regexHelpTitle",
                            )}
                          >
                            {t(
                              "settings.advanced.privacyFilter.editor.regexHelpBody",
                            )}
                          </HelpTip>
                        )}

                        <HoverTip
                          content={t(
                            "settings.advanced.privacyFilter.editor.deleteRule",
                          )}
                        >
                          <IconButton
                            variant="quiet"
                            size="icon-compact"
                            data-unsaved-edit
                            label={t(
                              "settings.advanced.privacyFilter.editor.deleteRule",
                            )}
                            onClick={() => handleDeleteCustomRule(rule.id)}
                          >
                            <Trash2
                              aria-hidden="true"
                              className="h-4 w-4"
                              strokeWidth={1.5}
                            />
                          </IconButton>
                        </HoverTip>
                      </div>

                      <div className="grid gap-3 md:grid-cols-[minmax(0,1fr)_220px]">
                        <div className="space-y-1">
                          <label
                            htmlFor={patternInputId}
                            className="block text-caption font-medium text-fg-2"
                          >
                            {rule.matchType === "keyword"
                              ? t(
                                  "settings.advanced.privacyFilter.editor.keywordLabel",
                                )
                              : t(
                                  "settings.advanced.privacyFilter.editor.regexLabel",
                                )}
                          </label>
                          <Input
                            id={patternInputId}
                            value={rule.pattern}
                            onChange={(event) =>
                              handleUpdateCustomRule(rule.id, {
                                pattern: event.target.value,
                              })
                            }
                            placeholder={
                              rule.matchType === "keyword"
                                ? t(
                                    "settings.advanced.privacyFilter.editor.keywordPlaceholder",
                                  )
                                : t(
                                    "settings.advanced.privacyFilter.editor.regexPlaceholder",
                                  )
                            }
                            aria-invalid={Boolean(error)}
                            aria-describedby={error ? errorId : undefined}
                            className="font-mono text-caption"
                          />
                          {error && (
                            <p
                              id={errorId}
                              role="alert"
                              className="flex items-start gap-1 text-caption text-danger-text"
                            >
                              <CircleAlert
                                aria-hidden="true"
                                className="mt-0.5 h-3.5 w-3.5 shrink-0"
                                strokeWidth={1.5}
                              />
                              <span className="break-all">{error}</span>
                            </p>
                          )}
                        </div>

                        <div className="space-y-1">
                          <label
                            htmlFor={replacementInputId}
                            className="block text-caption font-medium text-fg-2"
                          >
                            {t(
                              "settings.advanced.privacyFilter.editor.replacementLabel",
                            )}
                          </label>
                          <Input
                            id={replacementInputId}
                            value={rule.replacement}
                            onChange={(event) =>
                              handleUpdateCustomRule(rule.id, {
                                replacement: event.target.value,
                              })
                            }
                            placeholder={t(
                              "settings.advanced.privacyFilter.editor.defaultPlaceholderHint",
                              { placeholder: customPlaceholder },
                            )}
                            className="font-mono text-caption"
                          />
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        ) : (
          <div className="space-y-3">
            <div
              className="flex flex-wrap items-center gap-2.5"
              data-unsaved-ignore
            >
              <SearchField
                value={searchQuery}
                onValueChange={setSearchQuery}
                placeholder={t(
                  "settings.advanced.privacyFilter.editor.searchPlaceholder",
                )}
                clearLabel={t(
                  "settings.advanced.privacyFilter.editor.clearSearch",
                )}
                containerClassName="min-w-[200px] flex-1"
              />
              <SegmentedControl<BuiltinCategoryFilter>
                size="sm"
                aria-label={t(
                  "settings.advanced.privacyFilter.editor.categoryLabel",
                )}
                value={categoryFilter}
                onValueChange={setCategoryFilter}
                items={categoryItems}
              />
              <SegmentedControl<BuiltinStatusFilter>
                size="sm"
                aria-label={t(
                  "settings.advanced.privacyFilter.editor.statusLabel",
                )}
                value={statusFilter}
                onValueChange={setStatusFilter}
                items={statusItems}
              />
            </div>

            {loadingBuiltins ? (
              <div className="rounded-panel border border-border bg-surface px-4 py-8 text-center text-body text-fg-2">
                {t("settings.advanced.privacyFilter.editor.loadingBuiltins")}
              </div>
            ) : filteredBuiltins.length === 0 ? (
              <div className="rounded-panel border border-border bg-surface px-4 py-8 text-center text-body text-fg-2">
                {t("settings.advanced.privacyFilter.editor.noMatchingBuiltins")}
              </div>
            ) : (
              <div className="divide-y divide-border overflow-hidden rounded-panel border border-border bg-surface">
                {filteredBuiltins.map((rule) => {
                  const rawOv = draftOverrides[rule.id];
                  const ov = normalizedOverrides[rule.id];
                  const enabled = ov?.enabled !== false;
                  const isModified = Boolean(ov);
                  const error = getBuiltinRuleError(rule.id);
                  const isExpanded =
                    expandedRuleId === rule.id || Boolean(error);
                  const { name, description } = localizedBuiltinText(rule);
                  const inputReplacement = rawOv?.replacement ?? "";
                  const defaultPlaceholder = defaultPlaceholderLabel(
                    rule.placeholderKind,
                  );
                  const effectivePlaceholder =
                    ov?.replacement ?? defaultPlaceholder;
                  const replacementId = `${baseId}-builtin-replacement-${rule.id}`;
                  const errorId = `${baseId}-builtin-error-${rule.id}`;

                  return (
                    <div
                      key={rule.id}
                      className={cn(
                        "px-4 py-3 transition-colors",
                        !enabled && "bg-subtle/40",
                      )}
                    >
                      <div className="flex items-start gap-3">
                        <div className="pt-0.5">
                          <Switch
                            size="sm"
                            checked={enabled}
                            onCheckedChange={(checked) =>
                              handleUpdateBuiltinOverride(rule.id, {
                                enabled: checked ? undefined : false,
                              })
                            }
                            aria-label={name}
                          />
                        </div>

                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span
                              className={cn(
                                "text-body font-medium",
                                enabled ? "text-fg-1" : "text-fg-2",
                              )}
                            >
                              {name}
                            </span>
                            {isModified && (
                              <span className="inline-flex h-5 items-center rounded-full bg-action-soft px-2 text-badge font-medium text-action-text">
                                {t(
                                  "settings.advanced.privacyFilter.editor.badgeModified",
                                )}
                              </span>
                            )}
                            {!enabled && (
                              <span className="inline-flex h-5 items-center rounded-full bg-subtle px-2 text-badge font-medium text-fg-2">
                                {t(
                                  "settings.advanced.privacyFilter.editor.badgeDisabled",
                                )}
                              </span>
                            )}
                            <span className="inline-flex h-5 items-center rounded-full border border-border px-2 font-mono text-badge text-fg-2">
                              {effectivePlaceholder}
                            </span>
                          </div>

                          {description && (
                            <p className="text-caption text-fg-2">
                              {description}
                            </p>
                          )}

                          {!isExpanded && (
                            <p className="truncate font-mono text-badge text-fg-3">
                              {rule.defaultPattern}
                            </p>
                          )}
                        </div>

                        <div className="flex shrink-0 items-center gap-1">
                          {isModified && (
                            <HoverTip
                              content={t(
                                "settings.advanced.privacyFilter.editor.resetRule",
                              )}
                            >
                              <IconButton
                                variant="quiet"
                                size="icon-compact"
                                data-unsaved-edit
                                label={t(
                                  "settings.advanced.privacyFilter.editor.resetRule",
                                )}
                                onClick={() => handleResetBuiltinRule(rule.id)}
                              >
                                <RotateCcw
                                  aria-hidden="true"
                                  className="h-3.5 w-3.5"
                                  strokeWidth={1.75}
                                />
                              </IconButton>
                            </HoverTip>
                          )}
                          <HoverTip
                            content={
                              isExpanded
                                ? t(
                                    "settings.advanced.privacyFilter.editor.collapseRule",
                                  )
                                : t(
                                    "settings.advanced.privacyFilter.editor.editRule",
                                  )
                            }
                          >
                            <IconButton
                              variant="quiet"
                              size="icon-compact"
                              label={
                                isExpanded
                                  ? t(
                                      "settings.advanced.privacyFilter.editor.collapseRule",
                                    )
                                  : t(
                                      "settings.advanced.privacyFilter.editor.editRule",
                                    )
                              }
                              onClick={() =>
                                setExpandedRuleId(isExpanded ? null : rule.id)
                              }
                            >
                              {isExpanded ? (
                                <ChevronUp
                                  aria-hidden="true"
                                  className="h-4 w-4"
                                  strokeWidth={1.75}
                                />
                              ) : (
                                <Pencil
                                  aria-hidden="true"
                                  className="h-3.5 w-3.5"
                                  strokeWidth={1.75}
                                />
                              )}
                            </IconButton>
                          </HoverTip>
                        </div>
                      </div>

                      {isExpanded && (
                        <div className="mt-3 space-y-3 border-t border-border pt-3 ps-9">
                          <div className="grid gap-3 md:grid-cols-[240px_minmax(0,1fr)] md:items-end">
                            <div className="space-y-1">
                              <label
                                htmlFor={replacementId}
                                className="block text-caption font-medium text-fg-2"
                              >
                                {t(
                                  "settings.advanced.privacyFilter.editor.replacementLabel",
                                )}
                              </label>
                              <Input
                                id={replacementId}
                                value={inputReplacement}
                                onChange={(event) =>
                                  handleUpdateBuiltinOverride(rule.id, {
                                    replacement: event.target.value,
                                  })
                                }
                                placeholder={t(
                                  "settings.advanced.privacyFilter.editor.defaultPlaceholderHint",
                                  { placeholder: defaultPlaceholder },
                                )}
                                className="font-mono text-caption"
                              />
                            </div>

                            {rule.keywords.length > 0 && (
                              <p className="text-caption text-fg-3">
                                {t(
                                  "settings.advanced.privacyFilter.editor.keywordsHint",
                                  { keywords: rule.keywords.join(", ") },
                                )}
                              </p>
                            )}
                          </div>

                          <div className="space-y-1">
                            <span className="block text-caption font-medium text-fg-2">
                              {t(
                                "settings.advanced.privacyFilter.editor.regexLabel",
                              )}
                            </span>
                            <pre className="m-0 overflow-x-auto whitespace-pre-wrap break-all rounded-control border border-border bg-subtle/40 px-2.5 py-2 font-mono text-caption text-fg-2">
                              {rule.defaultPattern}
                            </pre>
                            {error && (
                              <p
                                id={errorId}
                                role="alert"
                                className="flex items-start gap-1 text-caption text-danger-text"
                              >
                                <CircleAlert
                                  aria-hidden="true"
                                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                                  strokeWidth={1.5}
                                />
                                <span className="break-all">{error}</span>
                              </p>
                            )}
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {/* Test preview powered by the Rust privacy filter engine */}
        <section
          data-unsaved-ignore
          className="space-y-3 rounded-panel border border-border bg-surface p-4"
        >
          <div className="flex items-center gap-2">
            <h3 className="m-0 text-body font-semibold text-fg-1">
              {t("settings.advanced.privacyFilter.editor.previewTitle")}
            </h3>
            {sampleText.length > 0 && (
              <span
                className={cn(
                  "inline-flex h-5 items-center rounded-full px-2 text-badge font-medium tabular-nums",
                  previewResult.count > 0
                    ? "bg-success-soft text-success-text"
                    : "bg-subtle text-fg-2",
                )}
              >
                {previewBusy
                  ? t("settings.advanced.privacyFilter.editor.previewChecking")
                  : t("settings.advanced.privacyFilter.editor.previewHits", {
                      count: previewResult.count,
                    })}
              </span>
            )}
            {previewResult.errors.length > 0 && (
              <span className="ms-auto inline-flex h-5 items-center rounded-full bg-danger-soft px-2 text-badge font-medium tabular-nums text-danger-text">
                {t("settings.advanced.privacyFilter.editor.previewErrors", {
                  count: previewResult.errors.length,
                })}
              </span>
            )}
          </div>

          <div className="grid gap-3 md:grid-cols-2">
            <div className="space-y-1.5">
              <label
                htmlFor={`${baseId}-preview-input`}
                className="block text-caption font-medium text-fg-2"
              >
                {t("settings.advanced.privacyFilter.editor.previewInputLabel")}
              </label>
              <Textarea
                id={`${baseId}-preview-input`}
                value={sampleText}
                onChange={(event) => setSampleText(event.target.value)}
                placeholder={t(
                  "settings.advanced.privacyFilter.editor.previewInputPlaceholder",
                )}
                className="min-h-[96px] font-mono text-caption"
              />
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor={`${baseId}-preview-output`}
                className="block text-caption font-medium text-fg-2"
              >
                {t("settings.advanced.privacyFilter.editor.previewOutputLabel")}
              </label>
              <Textarea
                id={`${baseId}-preview-output`}
                value={previewResult.redacted}
                readOnly
                placeholder={t(
                  "settings.advanced.privacyFilter.editor.previewOutputPlaceholder",
                )}
                className="min-h-[96px] bg-subtle/40 font-mono text-caption"
              />
            </div>
          </div>
        </section>
      </FullScreenPanel>

      <ConfirmDialog
        isOpen={showDiscardConfirm}
        title={t("settings.advanced.privacyFilter.editor.discardTitle")}
        message={t("settings.advanced.privacyFilter.editor.discardMessage")}
        confirmText={t("settings.advanced.privacyFilter.editor.discardConfirm")}
        onConfirm={() => {
          setShowDiscardConfirm(false);
          onClose();
        }}
        onCancel={() => setShowDiscardConfirm(false)}
      />
    </>
  );
}

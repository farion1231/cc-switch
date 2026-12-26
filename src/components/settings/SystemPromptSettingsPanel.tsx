import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, RefreshCw, Trash2 } from "lucide-react";
import type {
  CapturedSystemPrompt,
  SystemPromptRule,
} from "@/lib/api/settings";
import {
  SettingsCard,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { CapturedPromptRow } from "./system-prompt/CapturedPromptRow";
import { extractSectionContent } from "./system-prompt/promptText";
import { REFUSAL_SECTION_TAG } from "./system-prompt/constants";
import { PromptPreviewDialog } from "./system-prompt/PromptPreviewDialog";
import { RuleEditorDialog } from "./system-prompt/RuleEditorDialog";
import { RuleRow } from "./system-prompt/RuleRow";
import {
  emptyRule,
  normalizeApps,
  refusalRuleFromCapture,
  ruleFromCapture,
} from "./system-prompt/rules";
import { useSystemPromptSettings } from "./system-prompt/useSystemPromptSettings";

type EditorState = {
  rule: SystemPromptRule;
  sourceId?: string;
};

/**
 * 设置 → 本地路由 → 系统提示词：捕获预览 + 覆盖规则。
 *
 * 捕获只存在后端内存里（重启清空）；规则保存在 settings 表，本地路由的转发器在协议
 * 转换前对 Claude Code / Claude Desktop 的 `system` 应用第一条匹配且能生效的规则。
 */
export function SystemPromptSettingsPanel() {
  const { t, i18n } = useTranslation();
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const [preview, setPreview] = useState<CapturedSystemPrompt | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [deleting, setDeleting] = useState<SystemPromptRule | null>(null);
  const [clearingCaptures, setClearingCaptures] = useState(false);
  const dialogOpen =
    preview !== null ||
    editor !== null ||
    deleting !== null ||
    clearingCaptures;
  const settings = useSystemPromptSettings(dialogOpen);
  const {
    config,
    loading,
    captures,
    capturesBusy,
    updateConfig,
    refreshCaptures,
    clearCaptures,
    saveRule,
    toggleRule,
    deleteRule,
  } = settings;

  if (loading) return null;
  if (settings.loadFailed)
    return (
      <div
        role="alert"
        className="flex items-center justify-between gap-2 text-caption text-fg-2"
      >
        {t("systemPrompt.loadFailed")}
        <Button
          variant="neutral"
          size="compact"
          onClick={() => settings.retryLoad()}
        >
          {t("systemPrompt.editor.retryLoad")}
        </Button>
      </div>
    );

  const openEditorFromCapture = (
    item: CapturedSystemPrompt,
    rule: SystemPromptRule,
  ) => {
    setEditor({
      rule,
      sourceId: item.id,
    });
  };

  const openEdit = (rule: SystemPromptRule) => {
    setEditor({
      rule: { ...rule, apps: normalizeApps(rule.apps) },
    });
  };

  const saveRuleAndClose = async (rule: SystemPromptRule) => {
    if (await saveRule(rule)) setEditor(null);
  };

  const confirmDelete = () => {
    if (!deleting) return;
    const id = deleting.id;
    setDeleting(null);
    deleteRule(id);
  };

  const confirmClearCaptures = () => {
    setClearingCaptures(false);
    void clearCaptures();
  };

  return (
    <>
      <SettingsCard>
        <SettingsSwitchRow
          disabled={settings.saving}
          label={t("systemPrompt.enabled")}
          description={t("systemPrompt.enabledDescription")}
          checked={config.enabled}
          onCheckedChange={(checked) => updateConfig({ enabled: checked })}
        />
        <SettingsSwitchRow
          disabled={settings.saving}
          label={t("systemPrompt.captureEnabled")}
          description={t("systemPrompt.captureEnabledDescription")}
          checked={config.captureEnabled}
          onCheckedChange={(checked) =>
            updateConfig({ captureEnabled: checked })
          }
        />
      </SettingsCard>

      {/* 捕获到的系统提示词 */}
      <div
        className="grid overflow-hidden rounded-panel border border-border bg-surface"
        style={{ gridTemplateColumns: "minmax(0,1fr) auto auto auto" }}
      >
        <div
          className="col-span-4 grid items-center gap-x-2 gap-y-2 px-4 py-3"
          style={{ gridTemplateColumns: "subgrid" }}
        >
          <div className="min-w-0">
            <div className="flex items-center gap-1.5 text-body font-medium text-fg-1">
              {t("systemPrompt.capturesTitle")}
              <Badge
                variant="outline"
                className="border-border bg-subtle text-fg-2"
              >
                {captures.length}
              </Badge>
            </div>
            {!config.captureEnabled && (
              <div className="mt-0.5 text-caption text-fg-2">
                {t("systemPrompt.captureOffHint")}
              </div>
            )}
          </div>
          <span aria-hidden="true" className="col-start-2" />
          <Button
            variant="quiet"
            size="compact"
            className="col-start-3 w-full justify-start"
            disabled={capturesBusy}
            onClick={() => void refreshCaptures()}
          >
            <RefreshCw
              className={cn("h-3.5 w-3.5", capturesBusy && "animate-spin")}
            />
            {t("systemPrompt.refresh")}
          </Button>
          <Button
            variant="quiet"
            size="compact"
            className="col-start-4 w-full justify-start hover:text-danger-text"
            disabled={captures.length === 0}
            onClick={() => setClearingCaptures(true)}
          >
            <Trash2 className="h-3.5 w-3.5" />
            {t("systemPrompt.clear")}
          </Button>
        </div>
        {captures.length === 0 ? (
          <div className="col-span-4 border-t border-border px-4 py-4 text-caption text-fg-2">
            {t("systemPrompt.capturesEmpty")}
          </div>
        ) : (
          <div className="contents">
            {captures.map((item) => (
              <CapturedPromptRow
                key={item.id}
                item={item}
                language={language}
                onPreview={() => setPreview(item)}
                onEditRefusal={
                  extractSectionContent(
                    item.text,
                    REFUSAL_SECTION_TAG,
                    item.blockEnds,
                  ) !== null
                    ? () =>
                        openEditorFromCapture(
                          item,
                          refusalRuleFromCapture(item, t),
                        )
                    : undefined
                }
                onUseAsRule={() =>
                  openEditorFromCapture(item, ruleFromCapture(item, t))
                }
              />
            ))}
          </div>
        )}
      </div>

      {/* 覆盖规则 */}
      <div className="overflow-hidden rounded-panel border border-border bg-surface">
        <div className="flex flex-wrap items-center gap-2 px-4 py-3">
          <div className="flex items-center gap-1.5 text-body font-medium text-fg-1">
            {t("systemPrompt.rulesTitle")}
            <Badge
              variant="outline"
              className="border-border bg-subtle text-fg-2"
            >
              {config.rules.length}
            </Badge>
            <span className="text-caption font-normal text-fg-2">
              {t("systemPrompt.firstMatchNote")}
            </span>
          </div>
          <div className="ms-auto flex items-center gap-2">
            <Button
              variant="quiet"
              size="compact"
              onClick={() => setEditor({ rule: emptyRule() })}
            >
              <Plus className="h-3.5 w-3.5" />
              {t("systemPrompt.newRule")}
            </Button>
          </div>
        </div>
        {config.rules.length === 0 ? (
          <div className="border-t border-border px-4 py-4 text-caption text-fg-2">
            {t("systemPrompt.rulesEmpty")}
          </div>
        ) : (
          <div className="divide-y divide-border border-t border-border">
            {config.rules.map((rule) => (
              <RuleRow
                key={rule.id}
                rule={rule}
                saving={settings.saving}
                onToggle={(enabled) => toggleRule(rule.id, enabled)}
                onEdit={() => openEdit(rule)}
                onDelete={() => setDeleting(rule)}
              />
            ))}
          </div>
        )}
      </div>

      {preview && (
        <PromptPreviewDialog
          item={preview}
          onClose={() => setPreview(null)}
          onEditRefusal={(item) => {
            setPreview(null);
            openEditorFromCapture(item, refusalRuleFromCapture(item, t));
          }}
          onUseAsRule={(item) => {
            setPreview(null);
            openEditorFromCapture(item, ruleFromCapture(item, t));
          }}
        />
      )}

      {editor && (
        <RuleEditorDialog
          initialRule={editor.rule}
          sourceId={editor.sourceId}
          rules={config.rules}
          saving={settings.saving}
          captures={captures}
          onClose={() => setEditor(null)}
          onSave={(rule) => void saveRuleAndClose(rule)}
        />
      )}

      <ConfirmDialog
        isOpen={deleting !== null}
        variant="destructive"
        title={t("systemPrompt.deleteConfirmTitle")}
        message={t("systemPrompt.deleteConfirmMessage", {
          name: deleting?.name.trim() || t("systemPrompt.ruleNameFallback"),
        })}
        confirmText={t("systemPrompt.delete")}
        onConfirm={confirmDelete}
        onCancel={() => setDeleting(null)}
      />

      <ConfirmDialog
        isOpen={clearingCaptures}
        variant="info"
        title={t("systemPrompt.clearConfirmTitle")}
        message={t("systemPrompt.clearConfirmMessage")}
        confirmText={t("systemPrompt.clear")}
        onConfirm={confirmClearCaptures}
        onCancel={() => setClearingCaptures(false)}
      />
    </>
  );
}

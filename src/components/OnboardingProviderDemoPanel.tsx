import { SlidersHorizontal } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Notice } from "@/components/ui/notice";
import type { AppId } from "@/lib/api";
import { getTourDemoEndpoint } from "@/lib/onboardingTour";
import { cn } from "@/lib/utils";

interface OnboardingProviderDemoPanelProps {
  open: boolean;
  appId: AppId;
}

const DEMO_PRESETS = [
  { id: "deepseek", label: "DeepSeek", icon: "deepseek", selected: true },
  { id: "zhipu", label: "Zhipu GLM", icon: "zhipu", selected: false },
  { id: "kimi", label: "Moonshot / Kimi", icon: "kimi", selected: false },
] as const;

/**
 * 新手教程专用的只读「添加供应商」演示面板：展示模拟预设与预填表单，
 * 不发起任何 IPC 请求、不写入数据库或配置文件。
 */
export function OnboardingProviderDemoPanel({
  open,
  appId,
}: OnboardingProviderDemoPanelProps) {
  const { t } = useTranslation();

  return (
    <FullScreenPanel
      isOpen={open}
      trackUnsavedChanges={false}
      title={t("provider.addNewProvider")}
      subtitle={APP_DISPLAY_NAME[appId]}
      onClose={() => {}}
      actions={
        <Badge
          variant="outline"
          className="border-direct-border bg-direct-soft text-direct-text"
        >
          {t("tutorial.demo.badge")}
        </Badge>
      }
      footer={
        <>
          <Button type="button" variant="neutral" size="regular" disabled>
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="regular"
            disabled
            data-tour="demo-add-submit"
          >
            {t("common.add")}
          </Button>
        </>
      }
    >
      <div
        className="mx-auto max-w-3xl space-y-5"
        data-testid="tour-demo-panel"
      >
        <Notice tone="direct" title={t("tutorial.demo.panelNoticeTitle")}>
          {t("tutorial.demo.panelNoticeBody")}
        </Notice>

        <section
          data-tour="demo-add-preset"
          data-testid="tour-demo-presets"
          className="rounded-panel border border-border bg-surface p-4"
        >
          <div className="mb-3 text-caption font-semibold text-fg-2">
            {t("tutorial.demo.presetSectionTitle")}
          </div>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            {DEMO_PRESETS.map((preset) => (
              <div
                key={preset.id}
                aria-current={preset.selected ? "true" : undefined}
                className={cn(
                  "flex items-center gap-2 rounded-control border px-3 py-2 text-body",
                  preset.selected
                    ? "border-action bg-action-soft text-action-text font-medium"
                    : "border-border bg-subtle/40 text-fg-2",
                )}
              >
                <ProviderIconBox
                  icon={preset.icon}
                  name={preset.label}
                  className="h-6 w-6 bg-transparent text-fg-1"
                />
                <span className="min-w-0 truncate">{preset.label}</span>
              </div>
            ))}
            <div className="flex items-center gap-2 rounded-control border border-border bg-subtle/40 px-3 py-2 text-body text-fg-2">
              <span
                aria-hidden="true"
                className="flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] border border-border bg-surface text-fg-3"
              >
                <SlidersHorizontal className="h-3.5 w-3.5" />
              </span>
              <span className="min-w-0 truncate">
                {t("tutorial.demo.customPreset")}
              </span>
            </div>
          </div>
        </section>

        <section
          data-tour="demo-add-fields"
          data-testid="tour-demo-fields"
          className="space-y-4 rounded-panel border border-border bg-surface p-4"
        >
          <div className="grid gap-4 sm:grid-cols-2">
            <label className="space-y-1.5">
              <span className="block text-caption font-medium text-fg-2">
                {t("provider.name")}
              </span>
              <Input
                value={t("tutorial.demo.providerName")}
                readOnly
                tabIndex={-1}
              />
            </label>
            <label className="space-y-1.5">
              <span className="block text-caption font-medium text-fg-2">
                {t("tutorial.demo.endpointLabel")}
              </span>
              <Input
                value={getTourDemoEndpoint(appId)}
                readOnly
                tabIndex={-1}
                className="font-mono text-caption"
              />
            </label>
            <label className="space-y-1.5">
              <span className="block text-caption font-medium text-fg-2">
                {t("tutorial.demo.apiKeyLabel")}
              </span>
              <Input
                value="sk-demo-••••••••••••••••"
                readOnly
                tabIndex={-1}
                className="font-mono text-caption"
              />
            </label>
            <label className="space-y-1.5">
              <span className="block text-caption font-medium text-fg-2">
                {t("tutorial.demo.modelLabel")}
              </span>
              <Input
                value="deepseek-chat"
                readOnly
                tabIndex={-1}
                className="font-mono text-caption"
              />
            </label>
          </div>
        </section>
      </div>
    </FullScreenPanel>
  );
}

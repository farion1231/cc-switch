import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { DEFAULT_VISIBLE_APPS, orderAppIds } from "@/config/appConfig";
import { useProvidersQuery, useSettingsQuery } from "@/lib/query/queries";
import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import {
  prepareProviderCopy,
  type ProviderCopyDraft,
} from "@/lib/api/providerCopy";
import { FORMAT_LABEL } from "@/components/providers/CopyProviderDialog";
import {
  isOfficialAccount,
  usesManagedAccountAuth,
} from "@/utils/providerCapabilities";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import { toast } from "@/lib/toast";

interface Props {
  /** 正在添加供应商的应用（复制的目标） */
  app: AppId;
  onOpenDraft: (draft: ProviderCopyDraft) => void;
  onClose: () => void;
}

function SourceProviderList({
  source,
  pending,
  onPick,
}: {
  source: AppId;
  pending: string | null;
  onPick: (provider: Provider) => void;
}) {
  const { t } = useTranslation();
  const { data, isLoading } = useProvidersQuery(source);
  // 官方登录卡、托管账号卡没有可复制的端点和 Key（后端也拒绝），不列出
  const rows = useMemo(
    () =>
      Object.values(data?.providers ?? {}).filter(
        (provider) =>
          !isOfficialAccount(source, provider) &&
          !usesManagedAccountAuth(provider),
      ),
    [data, source],
  );
  if (isLoading) {
    return (
      <p role="status" className="py-8 text-center text-sm text-fg-2">
        {t("common.loading")}
      </p>
    );
  }
  if (rows.length === 0) {
    return (
      <p className="py-8 text-center text-sm text-fg-2">
        {t("providerPreset.fromExistingEmpty", {
          app: APP_DISPLAY_NAME[source],
        })}
      </p>
    );
  }
  return (
    <div className="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
      {rows.map((provider) => (
        <button
          key={provider.id}
          type="button"
          onClick={() => onPick(provider)}
          disabled={pending === provider.id}
          aria-current={pending === provider.id || undefined}
          aria-label={provider.name}
          className={cn(
            "flex h-[52px] min-w-0 items-center gap-3 rounded-panel border bg-surface px-3 text-start transition-colors hover:bg-subtle",
            pending === provider.id ? "border-border-strong" : "border-border",
          )}
        >
          <ProviderIconBox
            icon={provider.icon}
            name={provider.name}
            color={provider.iconColor}
            className="bg-surface"
            iconClassName="shrink-0 text-fg-1"
          />
          <span
            className="block min-w-0 flex-1 truncate text-body font-medium text-fg-1"
            title={provider.name}
          >
            {provider.name}
          </span>
        </button>
      ))}
    </div>
  );
}

/** 添加供应商第 1 步的「从已有供应商」：选一张已有的卡，预填当前应用的新增表单 */
export function ExistingProviderPickerDialog({
  app,
  onOpenDraft,
  onClose,
}: Props) {
  const { t } = useTranslation();
  const { data: settings } = useSettingsQuery();
  // 顺序和侧栏一致：应用页拖出来的顺序，只列显示着的应用
  const apps = useMemo(() => {
    const visible = { ...DEFAULT_VISIBLE_APPS, ...settings?.visibleApps };
    return orderAppIds(settings?.appOrder).filter((id) => visible[id]);
  }, [settings?.appOrder, settings?.visibleApps]);
  const [source, setSource] = useState<AppId>(app);
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState("");
  const sequence = useRef(0);
  useEffect(
    () => () => {
      sequence.current++;
    },
    [],
  );
  const close = () => {
    sequence.current++;
    onClose();
  };
  // 当前应用里的卡也走复制到其他应用的转换，只带端点、Key、模型和协议
  const pick = async (provider: Provider) => {
    const request = ++sequence.current;
    setPending(provider.id);
    setError("");
    try {
      const draft = await prepareProviderCopy(source, provider, app);
      if (request !== sequence.current) return;
      if (draft.fallback) {
        toast.warning(
          t("copyProvider.protocolFallback", {
            app: APP_DISPLAY_NAME[app],
            from: FORMAT_LABEL[draft.fallback.from],
            to: FORMAT_LABEL[draft.fallback.to],
          }),
        );
      }
      onOpenDraft(draft);
    } catch (err) {
      if (request === sequence.current) {
        setError(extractErrorMessage(err) || t("common.unknown"));
        setPending(null);
      }
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className="max-w-xl" zIndex="alert">
        <DialogHeader>
          <DialogTitle>{t("providerPreset.fromExistingTitle")}</DialogTitle>
          <DialogDescription className="sr-only">
            {t("providerPreset.fromExistingDetail")}
          </DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-auto flex-col gap-3 px-6 py-4">
          <div className="-mx-0.5 shrink-0 overflow-x-auto px-0.5 pb-1">
            <SegmentedControl
              size="sm"
              aria-label={t("providerPreset.fromExistingAppsLabel")}
              value={source}
              onValueChange={(next) => {
                sequence.current++;
                setSource(next);
                setPending(null);
                setError("");
              }}
              items={apps.map((id) => ({
                value: id,
                label: (
                  <>
                    <span aria-hidden="true" className="inline-flex">
                      <AppGlyph
                        app={id}
                        size={14}
                        badgeClassName="bg-surface"
                      />
                    </span>
                    {APP_DISPLAY_NAME[id]}
                  </>
                ),
              }))}
            />
          </div>
          <div className="min-h-[160px] flex-auto overflow-y-auto overscroll-contain p-0.5">
            <SourceProviderList
              key={source}
              source={source}
              pending={pending}
              onPick={(provider) => void pick(provider)}
            />
          </div>
          {pending && (
            <p role="status" className="text-sm text-fg-2">
              {t("common.loading")}
            </p>
          )}
          {error && (
            <p role="alert" className="text-sm text-danger-text">
              {error}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            {t("common.cancel")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

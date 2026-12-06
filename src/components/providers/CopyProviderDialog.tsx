import { useEffect, useRef, useState } from "react";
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
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { useToolManagement } from "@/components/apps/useToolManagement";
import {
  rowAppId,
  useAppInstallationGroups,
} from "@/components/apps/useAppInstallationGroups";
import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import {
  prepareProviderCopy,
  type ProviderCopyDraft,
  type ProviderCopyFormat,
} from "@/lib/api/providerCopy";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import { toast } from "@/lib/toast";

/** 协议名是技术字面量，各语言原样显示 */
export const FORMAT_LABEL: Record<ProviderCopyFormat, string> = {
  anthropic: "Anthropic Messages",
  openai_chat: "OpenAI Chat Completions",
  openai_responses: "OpenAI Responses",
  gemini_native: "Gemini",
};

interface Props {
  app: AppId;
  appOrder?: string[];
  provider: Provider;
  onDuplicateHere: (provider: Provider) => Promise<boolean>;
  onOpenDraft: (app: AppId, draft: ProviderCopyDraft) => void;
  onClose: () => void;
}

function CopyTargetCards({
  source,
  appOrder,
  pending,
  onPick,
}: {
  source: AppId;
  appOrder?: string[];
  pending: AppId | null;
  onPick: (app: AppId) => void;
}) {
  const tools = useToolManagement();
  const { sections } = useAppInstallationGroups(tools, appOrder, source);
  return (
    <div className="flex min-h-0 flex-auto flex-col gap-4 overflow-y-auto overscroll-contain p-0.5">
      {sections.map((group) => (
        <section
          key={group.key}
          aria-label={group.title}
          className="flex flex-col gap-2"
        >
          <h3 className="px-0.5 text-caption font-medium text-fg-2">
            {group.title}
          </h3>
          <div className="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
            {group.rows.map((row) => {
              const id = rowAppId(row);
              return (
                <button
                  key={id}
                  type="button"
                  onClick={() => onPick(id)}
                  disabled={pending === id}
                  aria-current={pending === id || undefined}
                  aria-label={APP_DISPLAY_NAME[id]}
                  className={cn(
                    "flex h-[52px] min-w-0 items-center gap-3 rounded-panel border bg-surface px-3 text-start transition-colors hover:bg-subtle",
                    pending === id ? "border-border-strong" : "border-border",
                  )}
                >
                  <span
                    aria-hidden="true"
                    className="flex h-8 w-8 shrink-0 items-center justify-center rounded-[8px] border border-border bg-surface"
                  >
                    <AppGlyph app={id} size={22} badgeClassName="bg-surface" />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span
                      className="block truncate text-body font-medium text-fg-1"
                      title={APP_DISPLAY_NAME[id]}
                    >
                      {APP_DISPLAY_NAME[id]}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        </section>
      ))}
    </div>
  );
}

export function CopyProviderDialog({
  app,
  appOrder,
  provider,
  onDuplicateHere,
  onOpenDraft,
  onClose,
}: Props) {
  const { t } = useTranslation();
  const [other, setOther] = useState(false);
  const [pendingTarget, setPendingTarget] = useState<AppId | null>(null);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  const titleRef = useRef<HTMLHeadingElement>(null);
  const sequence = useRef(0);
  const saving = useRef(false);
  useEffect(
    () => () => {
      sequence.current++;
    },
    [],
  );
  const close = () => {
    if (!saving.current) {
      sequence.current++;
      onClose();
    }
  };
  const openDraft = async (dest: AppId) => {
    const request = ++sequence.current;
    setPendingTarget(dest);
    setError("");
    setWorking(true);
    try {
      const draft = await prepareProviderCopy(app, provider, dest);
      if (request !== sequence.current) return;
      if (draft.fallback) {
        toast.warning(
          t("copyProvider.protocolFallback", {
            app: APP_DISPLAY_NAME[dest],
            from: FORMAT_LABEL[draft.fallback.from],
            to: FORMAT_LABEL[draft.fallback.to],
          }),
        );
      }
      onOpenDraft(dest, draft);
    } catch (err) {
      if (request === sequence.current) {
        setError(extractErrorMessage(err) || t("common.unknown"));
        setPendingTarget(null);
      }
    } finally {
      if (request === sequence.current) setWorking(false);
    }
  };
  const copyHere = async () => {
    if (working || saving.current) return;
    saving.current = true;
    setWorking(true);
    setError("");
    try {
      if (await onDuplicateHere(provider)) onClose();
    } catch (err) {
      setError(extractErrorMessage(err) || t("common.unknown"));
    } finally {
      saving.current = false;
      setWorking(false);
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent
        className={other ? "max-w-xl" : "max-w-sm"}
        zIndex="alert"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          titleRef.current?.focus({ preventScroll: true });
        }}
      >
        <DialogHeader>
          <DialogTitle
            ref={titleRef}
            tabIndex={-1}
            className="break-words focus:outline-none"
          >
            {t("copyProvider.title", { name: provider.name })}
          </DialogTitle>
          <DialogDescription className="sr-only">
            {t("copyProvider.target")}
          </DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-auto flex-col gap-3 px-6 py-4">
          {([false, true] as const).map((value) => (
            <label
              key={String(value)}
              className="flex items-center gap-2 text-sm"
            >
              <input
                type="radio"
                className="ui-radio"
                name="copy-destination"
                checked={other === value}
                disabled={saving.current}
                onChange={() => {
                  sequence.current++;
                  setOther(value);
                  setPendingTarget(null);
                  setError("");
                  setWorking(false);
                }}
              />
              {value
                ? t("copyProvider.other")
                : t("copyProvider.here", { app: APP_DISPLAY_NAME[app] })}
            </label>
          ))}
          {other && (
            <CopyTargetCards
              source={app}
              appOrder={appOrder}
              pending={pendingTarget}
              onPick={(dest) => void openDraft(dest)}
            />
          )}
          {working && other && (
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
          <Button variant="outline" disabled={saving.current} onClick={close}>
            {t("common.cancel")}
          </Button>
          {!other && (
            <Button disabled={working} onClick={() => void copyHere()}>
              {t("copyProvider.confirm")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

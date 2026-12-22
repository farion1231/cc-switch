import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { MonitorSmartphone, Settings2 } from "lucide-react";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Select,
  SelectTrigger,
  SelectContent,
  SelectItem,
  SelectValue,
} from "@/components/ui/select";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetFooter,
  SheetDescription,
} from "@/components/ui/sheet";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { extractErrorMessage } from "@/utils/errorUtils";

type Props = { current: string | null; providers: Provider[] };
type Choice = [string, string | null];

export function CodexIdentity({ current, providers }: Props) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<Choice>();
  const [busy, setBusy] = useState(false);
  const { data, isLoading, isError } = useQuery({
    queryKey: ["providers", "codex", "identity", current],
    queryFn: () => invoke<Choice | null>("codex_identity"),
    retry: false,
  });
  const accounts = providers.filter((p) => p.category === "official");
  const models = providers.filter(
    (p) =>
      p.category !== "official" &&
      (!p.meta?.apiFormat || p.meta.apiFormat === "openai_responses"),
  );
  const follow = accounts.some((p) => p.id === current);
  const active = data && data[0] === current ? data : null;
  const [model, official] =
    draft ?? active ?? (follow ? ["", current] : ["", null]);
  const valid =
    (!official || accounts.some((p) => p.id === official)) &&
    (model ? models.some((p) => p.id === model) : !!official);
  const label = t("codexIdentity.title");
  const accountName = active
    ? active[1]
      ? (accounts.find((p) => p.id === active[1])?.name ??
        t("codexIdentity.missing"))
      : t("codexIdentity.off")
    : null;
  const disabled = busy || isLoading || isError;
  async function apply() {
    if (!valid || disabled) return;
    setBusy(true);
    try {
      await invoke("switch_codex_identity", { official, model: model || null });
      setOpen(false);
      setDraft(undefined);
      await client.invalidateQueries({ queryKey: ["providers", "codex"] });
      toast.success(t("codexIdentity.applied"));
    } catch (e) {
      toast.error(extractErrorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  function picker(
    title: string,
    items: Provider[],
    value: string | null,
    empty: string,
    change: (value: string) => void,
  ) {
    return (
      <div className="space-y-1.5">
        <label className="text-caption font-semibold text-fg-2">{title}</label>
        <Select
          value={value ? `provider:${value}` : "default"}
          onValueChange={(v) => change(v === "default" ? "" : v.slice(9))}
          disabled={disabled}
        >
          <SelectTrigger className="h-9" aria-label={title}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent className="z-[70]">
            <SelectItem value="default">{empty}</SelectItem>
            {items.map((p) => (
              <SelectItem key={p.id} value={`provider:${p.id}`}>
                {p.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    );
  }
  return (
    <>
      <HoverTip content={accountName ? `${label} · ${accountName}` : label}>
        <Button
          variant="quiet"
          size="compact"
          className="h-8 min-w-8 max-w-40 shrink-0 px-2"
          aria-label={label}
          onClick={() => setOpen(true)}
        >
          {accountName ? (
            <>
              <MonitorSmartphone
                className="h-4 w-4 shrink-0 text-direct-text"
                strokeWidth={1.75}
              />
              <span className="truncate text-caption">{accountName}</span>
            </>
          ) : (
            <Settings2 className="h-4 w-4" strokeWidth={1.75} />
          )}
        </Button>
      </HoverTip>
      <Sheet
        open={open}
        onOpenChange={(next) => {
          if (!busy) {
            setOpen(next);
            setDraft(undefined);
          }
        }}
      >
        <SheetContent width={420} closeLabel={t("common.close")}>
          <SheetHeader>
            <SheetTitle>{label}</SheetTitle>
            <SheetDescription>
              {APP_DISPLAY_NAME.codex} · {t("mode.names.direct")}
            </SheetDescription>
          </SheetHeader>
          <SheetBody className="space-y-4">
            {picker(
              t("codexIdentity.account"),
              accounts,
              official,
              t("codexIdentity.off"),
              (id) => setDraft([model, id || null]),
            )}
            {picker(
              t("codexIdentity.model"),
              models,
              model,
              t(official ? "codexIdentity.follow" : "codexIdentity.choose"),
              (id) => setDraft([id, official]),
            )}
            <p className="text-caption text-fg-2">
              {t(isError ? "codexIdentity.missing" : "codexIdentity.help")}
            </p>
          </SheetBody>
          <SheetFooter>
            <Button
              variant="neutral"
              disabled={busy}
              onClick={() => {
                setOpen(false);
                setDraft(undefined);
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button disabled={disabled || !valid} onClick={apply}>
              {t("codexIdentity.apply")}
            </Button>
          </SheetFooter>
        </SheetContent>
      </Sheet>
    </>
  );
}

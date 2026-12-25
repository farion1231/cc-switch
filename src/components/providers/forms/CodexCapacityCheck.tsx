import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";

type Result =
  | "available"
  | "capacity"
  | "policyCapacity"
  | "quota"
  | "rate"
  | "auth"
  | "network"
  | "rejected"
  | "unknown";
let lastModel = "";

export function CodexCapacityCheck({
  accountId,
  login,
}: {
  accountId: string;
  login: string;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [model, setModel] = useState("");
  const [result, setResult] = useState<Result | "pending" | null>(null);
  const pending = result === "pending";
  async function check() {
    if (pending || !model.trim()) return;
    lastModel = model.trim();
    setResult("pending");
    try {
      setResult(
        await invoke<Result>("check_codex_capacity", {
          accountId,
          model: lastModel,
        }),
      );
    } catch {
      setResult("unknown");
    }
  }
  return (
    <>
      <Button
        type="button"
        variant="neutral"
        size="compact"
        className="shrink-0"
        aria-label={t("codexProbe.title") + " " + login}
        onClick={() => {
          if (!pending) {
            setModel(lastModel);
            setResult(null);
          }
          setOpen(true);
        }}
      >
        {t(pending ? "codexProbe.pending" : "codexProbe.title")}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent
          zIndex="alert"
          className="max-w-[440px] gap-4 bg-surface p-6"
        >
          <DialogTitle className="break-all">
            {t("codexProbe.title")} · {login}
          </DialogTitle>
          <DialogDescription>{t("codexProbe.hint")}</DialogDescription>
          <form
            className="grid gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              void check();
            }}
          >
            <Input
              aria-label={t("usage.modelId")}
              placeholder={t("usage.modelId")}
              maxLength={128}
              disabled={pending}
              value={model}
              onChange={(e) => {
                setModel(e.target.value);
                setResult(null);
              }}
            />
            <Button type="submit" disabled={pending || !model.trim()}>
              {t("codexProbe.run")}
            </Button>
            <div role="status" className="min-h-5">
              {result && t(`codexProbe.${result}`)}
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}

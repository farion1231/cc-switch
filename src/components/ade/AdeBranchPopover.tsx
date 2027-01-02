import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronDown, GitBranch, Loader2, Plus } from "lucide-react";
import { adeApi } from "@/lib/api/ade";
import type { AdeBranchInfo } from "@/types/ade";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";

interface AdeBranchPopoverProps {
  workspaceDir: string;
  activeBranch: string | null;
  worktreeMode: boolean;
  disabled?: boolean;
  onSelectBranch: (branch: string, create: boolean) => Promise<void>;
}

export function AdeBranchPopover({
  workspaceDir,
  activeBranch,
  worktreeMode,
  disabled = false,
  onSelectBranch,
}: AdeBranchPopoverProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [branches, setBranches] = useState<AdeBranchInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [newBranch, setNewBranch] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    adeApi
      .listBranches(workspaceDir)
      .then((list) => {
        if (!cancelled) setBranches(list);
      })
      .catch((error) => {
        if (!cancelled) {
          setBranches([]);
          setLoadError(error instanceof Error ? error.message : String(error));
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, workspaceDir]);

  const handleChoose = async (branch: string, create: boolean) => {
    const trimmed = branch.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    try {
      await onSelectBranch(trimmed, create);
      setNewBranch("");
      setOpen(false);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          disabled={disabled}
          aria-label={t("ade.branch.select")}
          className="inline-flex h-7 max-w-[180px] items-center gap-1 rounded-control border border-border bg-surface px-2 font-mono text-caption text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:cursor-not-allowed disabled:opacity-45"
        >
          <GitBranch
            className="h-3.5 w-3.5 shrink-0 text-fg-3"
            strokeWidth={1.6}
          />
          <span className="truncate">{activeBranch || "HEAD"}</span>
          <ChevronDown className="h-3 w-3 shrink-0 text-fg-3" />
        </button>
      </PopoverTrigger>

      <PopoverContent align="start" className="w-[260px] p-0">
        <div className="border-b border-border px-3 py-2 text-[11px] text-fg-3">
          {worktreeMode
            ? t("ade.branch.worktreeBaseHint")
            : t("ade.branch.checkoutHint")}
        </div>

        <div className="max-h-56 overflow-y-auto p-1">
          {loading ? (
            <div className="flex items-center justify-center gap-1.5 py-5 text-caption text-fg-3">
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              <span>{t("ade.branch.loading")}</span>
            </div>
          ) : loadError ? (
            <div className="px-2.5 py-4 text-center text-caption text-danger-text">
              {loadError}
            </div>
          ) : branches.length === 0 ? (
            <div className="py-4 text-center text-caption text-fg-3">
              {t("ade.branch.empty")}
            </div>
          ) : (
            branches.map((branch) => {
              const selected = branch.name === activeBranch;
              return (
                <button
                  key={branch.name}
                  type="button"
                  disabled={busy}
                  onClick={() => void handleChoose(branch.name, false)}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-control px-2 py-1.5 text-start text-caption transition-colors",
                    selected
                      ? "bg-selected text-fg-1"
                      : "text-fg-2 hover:bg-subtle hover:text-fg-1",
                  )}
                >
                  <Check
                    className={cn(
                      "h-3.5 w-3.5 shrink-0",
                      selected ? "opacity-100" : "opacity-0",
                    )}
                  />
                  <span className="min-w-0 flex-1 truncate font-mono">
                    {branch.name}
                  </span>
                  {worktreeMode && branch.isCurrent && !selected && (
                    <span className="shrink-0 rounded bg-subtle px-1 py-px text-[10px] text-fg-3">
                      HEAD
                    </span>
                  )}
                </button>
              );
            })
          )}
        </div>

        <div className="flex items-center gap-1.5 border-t border-border p-2">
          <Input
            value={newBranch}
            disabled={busy}
            onChange={(e) => setNewBranch(e.target.value)}
            placeholder={t("ade.branch.newPlaceholder")}
            className="h-7 min-w-0 flex-1 font-mono text-caption"
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void handleChoose(newBranch, true);
              }
            }}
          />
          <Button
            type="button"
            variant="neutral"
            size="icon-compact"
            aria-label={t("ade.branch.create")}
            disabled={busy || !newBranch.trim()}
            onClick={() => void handleChoose(newBranch, true)}
          >
            {busy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Plus className="h-3.5 w-3.5" />
            )}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}

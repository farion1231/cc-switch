import type { ReactNode } from "react";
import {
  CircleAlert,
  Loader2,
  Plus,
  RefreshCw,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ProviderIcon } from "@/components/ProviderIcon";
import { Button, type ButtonProps } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";

interface AccountGroupPanelProps {
  name: string;
  iconName: string;
  help: string;
  helpSide?: "top" | "bottom";
  actions: ReactNode;
  children: ReactNode;
}

export function AccountGroupAction({
  icon: Icon = Plus,
  busy = false,
  children,
  ...props
}: Pick<
  ButtonProps,
  | "id"
  | "onClick"
  | "disabled"
  | "aria-disabled"
  | "aria-describedby"
  | "children"
> & {
  icon?: LucideIcon;
  busy?: boolean;
}) {
  return (
    <Button
      type="button"
      variant="neutral"
      size="compact"
      className="gap-1.5 pe-3 ps-2.5"
      aria-busy={busy || undefined}
      {...props}
    >
      {busy ? (
        <Loader2
          aria-hidden="true"
          className="h-3.5 w-3.5 motion-safe:animate-spin"
        />
      ) : (
        <Icon aria-hidden="true" className="h-3.5 w-3.5" />
      )}
      {children}
    </Button>
  );
}

type AccountGroupStatusProps =
  | { state: "loading" }
  | { state: "error"; message: string; onRetry: () => void }
  | { state: "ready"; children: ReactNode };

export function AccountGroupStatus(
  props: AccountGroupStatusProps & { announce?: boolean },
) {
  const { t } = useTranslation();
  if (props.state === "error") {
    return (
      <div
        role={props.announce ? "alert" : undefined}
        className="flex items-center gap-3 border-t border-border py-3 pe-3 ps-4"
      >
        <CircleAlert
          aria-hidden="true"
          strokeWidth={1.5}
          className="h-4 w-4 shrink-0 text-danger-text"
        />
        <span className="min-w-0 flex-1 text-caption text-fg-1">
          {props.message}
        </span>
        <Button
          type="button"
          variant="neutral"
          size="compact"
          onClick={props.onRetry}
        >
          <RefreshCw
            aria-hidden="true"
            className="h-3.5 w-3.5"
            strokeWidth={1.5}
          />
          {t("authCenter.retry", { defaultValue: "重试" })}
        </Button>
      </div>
    );
  }
  return (
    <div
      role={props.announce ? "status" : undefined}
      className="flex flex-wrap items-center gap-2 border-t border-border py-3.5 pe-3 ps-4 text-caption text-fg-2"
    >
      {props.state === "loading" ? (
        <>
          <Loader2
            aria-hidden="true"
            className="h-3.5 w-3.5 motion-safe:animate-spin"
          />
          {t("authCenter.statusLoading", { defaultValue: "正在加载账号…" })}
        </>
      ) : (
        props.children
      )}
    </div>
  );
}

export function AccountGroupPanel({
  name,
  iconName,
  help,
  helpSide,
  actions,
  children,
}: AccountGroupPanelProps) {
  const { t } = useTranslation();
  return (
    <section
      aria-label={name}
      className="auth-group shrink-0 rounded-panel border border-border bg-surface"
    >
      <div className="flex h-[52px] items-center gap-3 pe-2.5 ps-4">
        <span
          aria-hidden="true"
          className="flex h-7 w-7 shrink-0 items-center justify-center text-fg-1"
        >
          <ProviderIcon icon={iconName} name={name} size={20} />
        </span>
        <div className="flex min-w-0 flex-1 items-center gap-0.5">
          <h2 className="m-0 truncate text-strong font-semibold text-fg-1">
            {name}
          </h2>
          <HelpTip
            title={t("authCenter.group.helpTitle", {
              defaultValue: "{{service}} 账号怎么用",
              service: name,
            })}
            side={helpSide}
          >
            {help}
          </HelpTip>
        </div>
        {actions}
      </div>
      {children}
    </section>
  );
}

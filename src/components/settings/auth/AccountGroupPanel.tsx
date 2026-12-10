import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ProviderIcon } from "@/components/ProviderIcon";
import { HelpTip } from "@/components/ui/help-tip";

interface AccountGroupPanelProps {
  name: string;
  iconName: string;
  help: string;
  helpSide?: "top" | "bottom";
  actions: ReactNode;
  children: ReactNode;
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

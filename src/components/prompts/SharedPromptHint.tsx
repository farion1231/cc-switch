import { useTranslation } from "react-i18next";
import type { AppId, SharedPrompt, SharedPromptPosition } from "@/lib/api";

interface SharedPromptHintProps {
  appId: AppId;
  position: SharedPromptPosition;
  sharedPrompts: SharedPrompt[];
}

export function SharedPromptHint({
  appId,
  position,
  sharedPrompts,
}: SharedPromptHintProps) {
  const { t } = useTranslation();
  const names = sharedPrompts
    .filter(
      (prompt) => prompt.position === position && prompt.apps.includes(appId),
    )
    .map(({ name }) => name)
    .join(t("mcpPage.listSeparator"));

  return names ? (
    <span className="text-caption text-fg-2">
      {t(`prompts.shared.${position}Hint`, { names })}
    </span>
  ) : null;
}

import { useTranslation } from "react-i18next";
import type { AppId, SharedPrompt, SharedPromptPosition } from "@/lib/api";
import { cn } from "@/lib/utils";
import { findSharedPromptNames } from "./promptUtils";

interface SharedPromptHintProps {
  appId: AppId;
  kind: SharedPromptPosition | "inline" | "off" | "unknown";
  content: string;
  sharedPrompts: SharedPrompt[];
}

export function SharedPromptHint({
  appId,
  kind,
  content,
  sharedPrompts,
}: SharedPromptHintProps) {
  const { t } = useTranslation();
  const inlineNames = findSharedPromptNames(content);
  const findInlineKind = (inlineName: string) => {
    const prompt = sharedPrompts.find(({ name }) => name === inlineName);
    if (!prompt) return "unknown";
    return prompt.apps.includes(appId) ? "inline" : "off";
  };
  const names =
    kind === "start" || kind === "end"
      ? sharedPrompts
          .filter(
            ({ name, position, apps }) =>
              position === kind &&
              apps.includes(appId) &&
              !inlineNames.includes(name),
          )
          .map(({ name }) => name)
      : inlineNames.filter((name) => findInlineKind(name) === kind);

  return names.length ? (
    <span
      className={cn(
        "text-caption",
        kind === "off" || kind === "unknown"
          ? "text-warning-text"
          : "text-fg-2",
      )}
    >
      {t(`prompts.shared.${kind}Hint`, {
        names: names.join(t("mcpPage.listSeparator")),
      })}
    </span>
  ) : null;
}

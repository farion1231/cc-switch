import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Notice, NoticeSlot } from "@/components/ui/notice";
import { promptsApi } from "@/lib/api";
import { promptKeys, useSharedPromptIssuesQuery } from "@/lib/query/prompts";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { PromptScope } from "./PromptPageFrame";

export function SharedPromptNotices({ scope }: { scope: PromptScope }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const issues = useSharedPromptIssuesQuery();
  const [resolving, setResolving] = useState(false);
  const visibleIssues = (issues.data ?? []).filter(
    (issue) => scope === "shared" || issue.app === scope,
  );

  const resolve = async (action: () => Promise<void>) => {
    setResolving(true);
    try {
      await action();
    } catch (error) {
      toast.error(t("prompts.saveFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
    } finally {
      await queryClient.invalidateQueries({ queryKey: promptKeys.all });
      setResolving(false);
    }
  };

  return (
    <NoticeSlot className="shrink-0 px-6 pb-3">
      {visibleIssues.map((issue) => {
        const app = APP_DISPLAY_NAME[issue.app];
        if (issue.kind === "damaged") {
          return (
            <Notice
              key={issue.app}
              tone="warning"
              title={t("prompts.shared.damagedTitle", { app })}
              actions={
                <Button
                  variant="neutral"
                  size="compact"
                  onClick={() => void promptsApi.openFolder(issue.app)}
                >
                  {t("prompts.openFolder")}
                </Button>
              }
            >
              {t("prompts.shared.damagedBody")}
            </Notice>
          );
        }
        return (
          <Notice
            key={`${issue.app}-${issue.id}`}
            tone="warning"
            title={t("prompts.shared.editedTitle", { name: issue.name, app })}
            actions={
              <>
                <Button
                  variant="neutral"
                  size="compact"
                  disabled={resolving}
                  onClick={() =>
                    void resolve(() =>
                      promptsApi.discardSharedPromptEdit(issue.app, issue.id),
                    )
                  }
                >
                  {t("prompts.shared.restore")}
                </Button>
                <Button
                  variant="neutral"
                  size="compact"
                  disabled={resolving}
                  onClick={() =>
                    void resolve(() =>
                      promptsApi.keepSharedPromptEdit(issue.app, issue.id),
                    )
                  }
                >
                  {t("provider.editConflict.keepTheirs")}
                </Button>
              </>
            }
          >
            {t("prompts.shared.editedBody")}
          </Notice>
        );
      })}
    </NoticeSlot>
  );
}

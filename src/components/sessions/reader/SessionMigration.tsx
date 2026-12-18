import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowRightLeft } from "lucide-react";
import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { sessionsApi } from "@/lib/api/sessions";
import { toast } from "@/lib/toast";
import type { SessionMeta } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { isSessionAppId } from "../utils";
import { sessionMenuItemClass } from "../SessionItem";

const displayName = (id: string) =>
  isSessionAppId(id) ? APP_DISPLAY_NAME[id] : id;

export function SessionMigration({ session }: { session: SessionMeta }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const { data: targets } = useQuery({
    queryKey: [
      "sessionMigrationTargets",
      session.providerId,
      session.sourcePath,
      session.projectDir,
      session.lastActiveAt,
    ],
    queryFn: () => sessionsApi.migrationTargets(session),
    retry: false,
    gcTime: 0,
  });
  const migration = useMutation({
    mutationFn: (target: string) => sessionsApi.migrate(session, target),
    onSuccess: (_, target) => {
      toast.success(
        t("sessionManager.migration.success", { app: displayName(target) }),
      );
      void client.invalidateQueries({ queryKey: ["sessions"], exact: true });
    },
    onError: (error) =>
      toast.error(
        t("sessionManager.migration.failed", {
          error: extractErrorMessage(error),
        }),
      ),
  });
  if (!targets?.length) return null;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="outline" size="regular" disabled={migration.isPending}>
          <ArrowRightLeft className="h-3.5 w-3.5" />
          {t("sessionManager.migration.action", { defaultValue: "迁移到" })}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-64 rounded-panel p-1">
        <p className="px-2 py-1.5 text-caption text-fg-2">
          {t("sessionManager.migration.hint")}
        </p>
        {targets.map((target) => (
          <DropdownMenuItem
            key={target}
            className={sessionMenuItemClass}
            onSelect={() => migration.mutate(target)}
          >
            {displayName(target)}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

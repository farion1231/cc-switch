import type { TFunction } from "i18next";
import { toast } from "@/lib/toast";
import type { CodexHistorySplitHint } from "@/lib/api/providers";

/** 后端 `codex-unify-migration-finished` 事件：开启统一后的后台迁入跑完了（或失败）。 */
export const CODEX_UNIFY_MIGRATION_FINISHED_EVENT =
  "codex-unify-migration-finished";

export interface CodexUnifyMigrationFinished {
  migratedStateRows: number;
  migratedJsonlFiles: number;
  error?: string | null;
}

/** 迁完才算数：此刻重启 Codex，迁入的旧会话才会跟着当前供应商走。 */
export function showCodexUnifyMigrationFinished(
  payload: CodexUnifyMigrationFinished,
  t: TFunction,
) {
  if (payload.error) {
    toast.error(
      t("notifications.codexHistorySplit.migrationFailed", {
        defaultValue:
          "迁入旧会话失败：{{error}}。下次启动 CC Switch 会自动重试",
        error: payload.error,
      }),
      { duration: 10000, closeButton: true },
    );
    return;
  }
  // state DB 读不到时只剩 jsonl 的计数
  const count = payload.migratedStateRows || payload.migratedJsonlFiles;
  if (count <= 0) return;
  toast.success(
    t("notifications.codexHistorySplit.migrationFinished", {
      defaultValue: "已迁入 {{count}} 个旧会话，重启 Codex 后即可继续",
      count,
    }),
    { duration: 10000, closeButton: true },
  );
}

export const CODEX_HISTORY_SPLIT_EVENT = "codex-history-split";

// null 表示用户从设置里主动打开，方向由后端读取当前配置决定。
export function requestCodexMigration(hint: CodexHistorySplitHint | null) {
  window.dispatchEvent(
    new CustomEvent(CODEX_HISTORY_SPLIT_EVENT, { detail: hint }),
  );
}

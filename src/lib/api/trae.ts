import { invoke } from "@tauri-apps/api/core";

/**
 * Trae 账号（API Key 模式）命令封装。
 * 与后端 `commands/trae_account.rs` 一一对应（后端 `rename_all = "camelCase"`）。
 */
export interface TraeAccountView {
  id: string;
  name: string;
  url: string;
  keyTail: string;
  vendor?: string | null;
  addedAt: number;
  isDefault: boolean;
}

export const traeApi = {
  list: () => invoke<TraeAccountView[]>("trae_account_list"),
  upsert: (payload: {
    accountId: string;
    name: string;
    url: string;
    apiKey: string;
    vendor?: string;
  }) => invoke<TraeAccountView>("trae_account_upsert", payload),
  remove: (accountId: string) =>
    invoke<boolean>("trae_account_remove", { accountId }),
  switchAccount: (accountId: string) =>
    invoke<void>("trae_account_switch", { accountId }),
};

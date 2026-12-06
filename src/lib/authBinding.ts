import { isLinux, isMac, isWindows } from "@/lib/platform";
import type { Provider, ProviderMeta } from "@/types";

/** 能不能切 agy 的全局登录：和后端 `agy_account::keychain::supported` 一致。 */
export function canSwitchAgyAccount(): boolean {
  return isMac() || isWindows() || isLinux();
}

export function resolveManagedAccountId(
  meta: ProviderMeta | undefined,
  authProvider: string,
): string | null {
  const binding = meta?.authBinding;

  if (
    binding?.source === "managed_account" &&
    binding.authProvider === authProvider
  ) {
    return binding.accountId ?? null;
  }

  if (authProvider === "github_copilot") {
    return meta?.githubAccountId ?? null;
  }

  return null;
}

export function isDshCodexAccountProvider(
  appId: string,
  providerId: string | undefined,
  meta: ProviderMeta | undefined,
): boolean {
  return (
    appId === "dsh" &&
    providerId === "openai-codex" &&
    meta?.authBinding?.source === "managed_account" &&
    meta.authBinding.authProvider === "codex_oauth"
  );
}

export function isDshCodexOAuthRoute(
  appId: string,
  providerId: string | undefined,
  settings: Record<string, unknown> | undefined,
): boolean {
  if (appId !== "dsh" || providerId !== "openai-codex") return false;
  const options = settings?.options as Record<string, unknown> | undefined;
  const connectionValues = [
    settings?.api,
    settings?.baseURL,
    settings?.apiKeyEnv,
    options?.apiKey,
    options?.baseURL,
  ];
  const hasConnection = connectionValues.some(
    (value) => typeof value === "string" && value.trim() !== "",
  );
  const hasHeaders = [settings?.headers, options?.headers].some(
    (value) =>
      value != null &&
      (typeof value !== "object" || Object.keys(value).length > 0),
  );
  return !hasConnection && !hasHeaders;
}

/** Native DSH Codex uses its local binding, not the CLI or proxy default account. */
export function resolveDshCodexAccountId(
  appId: string,
  provider: Provider,
): string | null {
  return isDshCodexAccountProvider(appId, provider.id, provider.meta)
    ? resolveManagedAccountId(provider.meta, "codex_oauth")?.trim() || null
    : null;
}

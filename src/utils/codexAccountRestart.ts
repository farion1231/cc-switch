import type { QueryClient } from "@tanstack/react-query";
import { providersApi } from "@/lib/api";
import { desktopAppApi } from "@/lib/api/desktopApp";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { isWindows } from "@/lib/platform";
import type { ProvidersQueryData } from "@/lib/query/queries";
import type { Provider } from "@/types";
import { resolveCodexOfficialIdentity } from "@/utils/providerCapabilities";

// A device-local opt-in, independent of the manual restart confirmation setting.
const KEY = "cc-switch:restart-codex-on-account-switch";

export function autoRestartCodexEnabled(): boolean {
  try {
    return isWindows() && window.localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

export function setAutoRestartCodex(enabled: boolean): void {
  if (enabled) window.localStorage.setItem(KEY, "1");
  else window.localStorage.removeItem(KEY);
}

function managedAccount(provider?: Provider) {
  if (
    !provider ||
    resolveCodexOfficialIdentity("codex", provider) !== "managed_account"
  ) {
    return null;
  }
  return resolveManagedAccountId(provider.meta, "codex_oauth")?.trim();
}

// Capture the previous binding before the mutation refreshes the provider list.
export async function shouldRestartForCodexSwitch(
  target: Provider,
  queryClient: QueryClient,
): Promise<boolean> {
  if (!autoRestartCodexEnabled()) return false;
  const next = managedAccount(target);
  if (!next) return false;
  const list = queryClient.getQueryData<ProvidersQueryData>([
    "providers",
    "codex",
  ]);
  if (!list) return false;
  const current = await providersApi.getCurrent("codex").catch(() => null);
  if (!current || current === target.id) return false;
  const previous = managedAccount(list.providers[current]);
  return Boolean(previous && previous !== next);
}

// A failed probe or a newer switch should leave the normal manual action intact.
export async function runningCodexAfterSwitch(
  targetId: string,
): Promise<string | null> {
  try {
    const status = await desktopAppApi.getStatus("codex");
    if (!status.supported || !status.installed || !status.running) return null;
    if (
      (await providersApi.getCurrent("codex")) !== targetId ||
      !autoRestartCodexEnabled()
    ) {
      return null;
    }
    return status.displayName || "Codex";
  } catch {
    return null;
  }
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { mcpApi } from "@/lib/api/mcp";
import type { McpServer, McpServersMap } from "@/types";
import { APP_IDS_WITH } from "@/config/appSpecs";

export type McpConnectionState =
  | "unchecked"
  | "checking"
  | "connected"
  | "authRequired"
  | "disconnected";

type PersistedConnectionState = "connected" | "authRequired" | "disconnected";

type CheckResult = {
  /** Non-reversible hash of the connection config (never persists credentials). */
  configHash: string;
  state: PersistedConnectionState;
};

type ActiveCheck = {
  configHash: string;
  foreground: boolean;
};

const STORAGE_KEY = "cc-switch:mcp-connectivity:v1";

const isEnabled = (server: McpServer) =>
  APP_IDS_WITH.mcp.some((app) => server.apps[app]);

function hashString(input: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input.charCodeAt(i);
    h1 ^= ch;
    h1 = Math.imul(h1, 0x01000193);
    h2 = Math.imul(h2 ^ ch, 0x85ebca6b);
  }
  return `${(h1 >>> 0).toString(36)}-${(h2 >>> 0).toString(36)}`;
}

const configHashOf = (server: McpServer) =>
  hashString(JSON.stringify(server.server));

function isPersistedState(value: unknown): value is PersistedConnectionState {
  return (
    value === "connected" ||
    value === "authRequired" ||
    value === "disconnected"
  );
}

function readStoredResults(): Record<string, CheckResult> {
  if (typeof sessionStorage === "undefined") return {};
  try {
    const raw = sessionStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const next: Record<string, CheckResult> = {};
    for (const [id, entry] of Object.entries(parsed)) {
      if (
        entry &&
        typeof entry === "object" &&
        "configHash" in entry &&
        "state" in entry &&
        typeof entry.configHash === "string" &&
        entry.configHash.length > 0 &&
        isPersistedState(entry.state)
      ) {
        next[id] = { configHash: entry.configHash, state: entry.state };
      }
    }
    return next;
  } catch {
    return {};
  }
}

function writeStoredResults(results: Record<string, CheckResult>) {
  if (typeof sessionStorage === "undefined") return;
  try {
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify(results));
  } catch {
    // Ignore storage quota or privacy-mode restrictions.
  }
}

/**
 * Fetches live MCP connectivity on page mount/reload and config changes, while
 * keeping settled results in sessionStorage (keyed by a non-reversible config
 * hash so credentials never persist) to avoid reverting to "unchecked" on reload.
 */
export function useMcpConnectivity(servers: McpServersMap | undefined) {
  const [results, setResults] =
    useState<Record<string, CheckResult>>(readStoredResults);
  const [checkingConfigs, setCheckingConfigs] = useState<
    Record<string, ActiveCheck>
  >({});
  // Only the latest request for a server may write its result.
  const generationRef = useRef(0);
  const latestRef = useRef<Record<string, number>>({});
  // Hash of each server's latest unfinished check.
  const runningRef = useRef(new Map<string, string>());
  // Hash of each enabled server already auto-checked in this hook lifetime.
  const autoCheckedRef = useRef(new Map<string, string>());
  const cancelsRef = useRef(new Set<() => void>());

  const cancelAll = useCallback(() => {
    for (const cancel of cancelsRef.current) cancel();
    cancelsRef.current.clear();
    runningRef.current.clear();
    setCheckingConfigs({});
  }, []);

  useEffect(
    () => () => {
      cancelAll();
      autoCheckedRef.current.clear();
    },
    [cancelAll],
  );

  const check = useCallback(
    (ids: string[], options?: { foreground?: boolean }) => {
      const foreground = options?.foreground ?? true;
      const hashes: Record<string, string> = {};
      const upgradeForegroundIds: string[] = [];
      for (const id of ids) {
        const server = servers?.[id];
        if (!server || !isEnabled(server)) continue;
        const hash = configHashOf(server);
        // The running check will answer for this config; don't probe it twice.
        if (runningRef.current.get(id) !== hash) {
          hashes[id] = hash;
        } else if (foreground) {
          upgradeForegroundIds.push(id);
        }
      }

      if (upgradeForegroundIds.length > 0) {
        setCheckingConfigs((previous) => {
          let changed = false;
          const next = { ...previous };
          for (const id of upgradeForegroundIds) {
            const active = next[id];
            if (active && !active.foreground) {
              next[id] = { ...active, foreground: true };
              changed = true;
            }
          }
          return changed ? next : previous;
        });
      }

      const targets = Object.keys(hashes);
      if (targets.length === 0) return;

      const generation = ++generationRef.current;
      for (const id of targets) {
        latestRef.current[id] = generation;
        runningRef.current.set(id, hashes[id]);
      }

      setCheckingConfigs((previous) => {
        const next = { ...previous };
        for (const id of targets) {
          next[id] = { configHash: hashes[id], foreground };
        }
        return next;
      });

      const pending = new Set(targets);
      const settle = (id: string, state: PersistedConnectionState) => {
        if (latestRef.current[id] !== generation) return;
        runningRef.current.delete(id);
        setCheckingConfigs((previous) => {
          if (!(id in previous)) return previous;
          const next = { ...previous };
          delete next[id];
          return next;
        });
        setResults((previous) => {
          const next = {
            ...previous,
            [id]: { configHash: hashes[id], state },
          };
          writeStoredResults(next);
          return next;
        });
      };

      let disposed = false;
      let cancel = () => {};
      const finish = () => cancelsRef.current.delete(cancel);
      const batch = mcpApi.startConnectivityChecks(
        targets,
        ({ serverId, status }) => {
          if (disposed || !pending.delete(serverId)) return;
          settle(serverId, status === "failed" ? "disconnected" : status);
          if (pending.size === 0) finish();
        },
      );
      cancel = () => {
        disposed = true;
        const cancelledIds: string[] = [];
        pending.forEach((id) => {
          if (latestRef.current[id] === generation) {
            runningRef.current.delete(id);
            cancelledIds.push(id);
          }
        });
        if (cancelledIds.length > 0) {
          setCheckingConfigs((previous) => {
            let changed = false;
            const next = { ...previous };
            for (const id of cancelledIds) {
              if (id in next) {
                delete next[id];
                changed = true;
              }
            }
            return changed ? next : previous;
          });
        }
        // Wait for registration even when cancelling wins the start-command race.
        void batch
          .then((id) => mcpApi.cancelConnectivityChecks(id))
          .catch(() => {});
      };
      cancelsRef.current.add(cancel);
      void batch.catch(() => {
        if (disposed) return;
        finish();
        pending.forEach((id) => settle(id, "disconnected"));
      });
    },
    [servers],
  );

  // Automatically fetch/refresh live connectivity when servers load, reload,
  // become enabled, or have their connection config modified.
  useEffect(() => {
    if (!servers) return;

    const enabledIds = new Set<string>();
    const toCheck: string[] = [];
    for (const [id, server] of Object.entries(servers)) {
      if (!isEnabled(server)) continue;
      enabledIds.add(id);
      const hash = configHashOf(server);
      if (autoCheckedRef.current.get(id) !== hash) {
        autoCheckedRef.current.set(id, hash);
        toCheck.push(id);
      }
    }

    for (const id of Array.from(autoCheckedRef.current.keys())) {
      if (!enabledIds.has(id)) {
        autoCheckedRef.current.delete(id);
      }
    }

    if (toCheck.length > 0) {
      check(toCheck, { foreground: false });
    }
  }, [servers, check]);

  // Prune deleted servers from persisted connectivity results.
  useEffect(() => {
    if (!servers) return;
    setResults((previous) => {
      const keys = Object.keys(previous);
      const stale = keys.some((id) => !(id in servers));
      if (!stale) return previous;
      const next: Record<string, CheckResult> = {};
      for (const id of keys) {
        if (id in servers) next[id] = previous[id];
      }
      writeStoredResults(next);
      return next;
    });
  }, [servers]);

  /** Check every enabled server, replacing any checks still running. */
  const checkAll = useCallback(() => {
    cancelAll();
    check(Object.keys(servers ?? {}), { foreground: true });
  }, [cancelAll, check, servers]);

  const checkServer = useCallback(
    (id: string) => check([id], { foreground: true }),
    [check],
  );

  // Metadata, filtering and toggling another app keep a result; editing the
  // connection config invalidates it until re-checked. Disabled servers have no state.
  const states = useMemo(() => {
    const next: Record<string, McpConnectionState> = {};
    for (const [id, server] of Object.entries(servers ?? {})) {
      if (!isEnabled(server)) continue;
      const hash = configHashOf(server);
      const result = results[id];
      const cached =
        result && result.configHash === hash ? result.state : undefined;
      const active = checkingConfigs[id];
      if (active && active.configHash === hash) {
        next[id] = active.foreground || !cached ? "checking" : cached;
      } else {
        next[id] = cached ?? "unchecked";
      }
    }
    return next;
  }, [servers, results, checkingConfigs]);

  const checking = Object.values(states).includes("checking");
  const canCheck = Object.keys(states).length > 0;

  return { states, checking, canCheck, checkAll, checkServer };
}

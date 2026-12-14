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
  batchKey: symbol;
  configHash: string;
  foreground: boolean;
  cancel: () => void;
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
export function useMcpConnectivity(
  servers: McpServersMap | undefined,
  // Probes can run local commands. Automatic checks require a session opt-in.
  { autoCheck = false }: { autoCheck?: boolean } = {},
) {
  const configs = useMemo(() => {
    if (!servers) return;
    const enabled = new Map<string, string>();
    for (const [id, server] of Object.entries(servers)) {
      if (isEnabled(server)) enabled.set(id, configHashOf(server));
    }
    return enabled;
  }, [servers]);
  const [results, setResults] =
    useState<Record<string, CheckResult>>(readStoredResults);
  const [checkingConfigs, setCheckingConfigs] = useState(
    () => new Map<string, ActiveCheck>(),
  );
  // Hash of each server's latest unfinished check.
  const runningRef = useRef(new Map<string, ActiveCheck>());
  // Hash of each enabled server already auto-checked in this hook lifetime.
  const autoCheckedRef = useRef(new Map<string, string>());

  const cancelAll = useCallback(() => {
    for (const active of runningRef.current.values()) active.cancel();
    setCheckingConfigs(new Map());
  }, []);

  useEffect(
    () => () => {
      cancelAll();
      autoCheckedRef.current = new Map();
    },
    [cancelAll],
  );

  const check = useCallback(
    (ids: string[], { foreground = true }: { foreground?: boolean } = {}) => {
      const running = runningRef.current;
      const pending = new Map<string, string>();
      let promoted = false;
      for (const id of ids) {
        const hash = configs?.get(id);
        if (!hash) continue;
        const active = running.get(id);
        // The running check will answer for this config; don't probe it twice.
        if (active?.configHash === hash) {
          if (foreground && !active.foreground) {
            running.set(id, { ...active, foreground: true });
            promoted = true;
          }
          continue;
        }
        active?.cancel();
        pending.set(id, hash);
      }
      if (pending.size === 0) {
        if (promoted) setCheckingConfigs(new Map(running));
        return;
      }

      // Only the latest request for a server may write its result.
      // Each batch owns its pending IDs. A retired ID cannot match a later
      // request, even if the server is re-created with exactly the same config.
      const settle = (id: string, state: PersistedConnectionState) => {
        const configHash = pending.get(id);
        if (!configHash) return;
        pending.delete(id);
        running.delete(id);
        setCheckingConfigs(new Map(running));
        setResults((previous) => ({
          ...previous,
          [id]: { configHash, state },
        }));
      };

      const batchKey = Symbol();
      for (const [id, configHash] of pending) {
        running.set(id, {
          batchKey,
          configHash,
          foreground,
          cancel: () => {
            if (!pending.delete(id)) return;
            running.delete(id);
            // Keep unrelated servers in the same batch running.
            if (pending.size > 0) return;
            // Wait for registration even when cancelling wins the start-command race.
            void batch
              .then((batchId) => mcpApi.cancelConnectivityChecks(batchId))
              .catch(() => {});
          },
        });
      }
      setCheckingConfigs(new Map(running));
      const batch = mcpApi.startConnectivityChecks(
        Array.from(pending.keys()),
        ({ serverId, status }) =>
          settle(serverId, status === "failed" ? "disconnected" : status),
      );
      void batch.catch(() => {
        for (const id of pending.keys()) settle(id, "disconnected");
      });
    },
    [configs],
  );

  useEffect(() => {
    // Rust cancels whole batches. Restart only manual requests that shared
    // a batch with background checks when the user opts out.
    const running = runningRef.current;
    const stop = new Set<symbol>();
    if (!autoCheck) {
      for (const active of running.values()) {
        if (!active.foreground) stop.add(active.batchKey);
      }
    }
    const retry: string[] = [];
    const previousSize = running.size;
    for (const [id, active] of running) {
      if (configs?.get(id) !== active.configHash) {
        active.cancel();
      } else if (stop.has(active.batchKey)) {
        active.cancel();
        if (active.foreground) retry.push(id);
      }
    }
    if (retry.length) check(retry);
    else if (running.size !== previousSize)
      setCheckingConfigs(new Map(running));
  }, [configs, autoCheck, check]);

  // Automatically fetch/refresh live connectivity when servers load, reload,
  // become enabled, or have their connection config modified.
  useEffect(() => {
    if (!autoCheck || !configs) {
      autoCheckedRef.current = new Map();
      return;
    }
    const toCheck: string[] = [];
    for (const [id, hash] of configs) {
      if (autoCheckedRef.current.get(id) !== hash) toCheck.push(id);
    }
    autoCheckedRef.current = configs;
    if (toCheck.length > 0) check(toCheck, { foreground: false });
  }, [autoCheck, configs, check]);

  // Prune deleted servers from persisted connectivity results.
  useEffect(() => {
    if (!configs) return;
    setResults((previous) => {
      const entries = Object.entries(previous);
      const current = entries.filter(
        ([id, result]) => configs.get(id) === result.configHash,
      );
      return current.length === entries.length
        ? previous
        : Object.fromEntries(current);
    });
  }, [configs]);

  useEffect(() => writeStoredResults(results), [results]);

  /** Check every enabled server, replacing any checks still running. */
  const checkAll = useCallback(() => {
    cancelAll();
    if (configs) check(Array.from(configs.keys()));
  }, [cancelAll, check, configs]);

  const checkServer = useCallback((id: string) => check([id]), [check]);

  // Metadata, filtering and toggling another app keep a result; editing the
  // connection config invalidates it until re-checked. Disabled servers have no state.
  const states = useMemo(() => {
    const next: Record<string, McpConnectionState> = {};
    if (!configs) return next;
    for (const [id, hash] of configs) {
      const result = results[id];
      const cached =
        result && result.configHash === hash ? result.state : undefined;
      const active = checkingConfigs.get(id);
      if (active && active.configHash === hash) {
        next[id] = active.foreground || !cached ? "checking" : cached;
      } else {
        next[id] = cached ?? "unchecked";
      }
    }
    return next;
  }, [configs, results, checkingConfigs]);

  const checking = Object.values(states).includes("checking");
  const canCheck = Object.keys(states).length > 0;

  return { states, checking, canCheck, checkAll, checkServer };
}

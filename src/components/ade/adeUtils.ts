import {
  ACTIVE_PROVIDER_SENTINEL,
  type AdeAvailableApp,
  type AdeProviderOption,
  type AdeTeamMember,
} from "@/types/ade";

export interface AdeSlashCommand {
  name: string;
  argsHintKey?: string;
  descKey: string;
  needsArg: boolean;
}

export const SLASH_COMMANDS: AdeSlashCommand[] = [
  {
    name: "add",
    argsHintKey: "ade.slash.args.member",
    descKey: "ade.slash.add",
    needsArg: true,
  },
  {
    name: "temp",
    argsHintKey: "ade.slash.args.member",
    descKey: "ade.slash.temp",
    needsArg: true,
  },
  {
    name: "remove",
    argsHintKey: "ade.slash.args.name",
    descKey: "ade.slash.remove",
    needsArg: true,
  },
  {
    name: "lead",
    argsHintKey: "ade.slash.args.name",
    descKey: "ade.slash.lead",
    needsArg: true,
  },
  {
    name: "cwd",
    argsHintKey: "ade.slash.args.path",
    descKey: "ade.slash.cwd",
    needsArg: false,
  },
  {
    name: "worktree",
    argsHintKey: "ade.slash.args.toggle",
    descKey: "ade.slash.worktree",
    needsArg: false,
  },
  { name: "ps", descKey: "ade.slash.ps", needsArg: false },
  {
    name: "stop",
    argsHintKey: "ade.slash.args.pid",
    descKey: "ade.slash.stop",
    needsArg: false,
  },
  { name: "clear", descKey: "ade.slash.clear", needsArg: false },
  { name: "new", descKey: "ade.slash.new", needsArg: false },
  { name: "help", descKey: "ade.slash.help", needsArg: false },
];

export interface ParsedSlashCommand {
  command: string;
  args: string;
}

export function parseSlashCommand(input: string): ParsedSlashCommand | null {
  const trimmed = input.trim();
  if (!trimmed.startsWith("/")) return null;
  const body = trimmed.slice(1);
  if (!body || /^\s/.test(body)) return null;
  const match = body.match(/^([A-Za-z][A-Za-z0-9_-]*)(?:\s+([\s\S]*))?$/);
  if (!match) return null;
  return {
    command: match[1].toLowerCase(),
    args: (match[2] ?? "").trim(),
  };
}

export function buildMemberName(
  appDisplayName: string,
  providerId: string,
  providerName: string,
  existing: AdeTeamMember[],
): string {
  const base =
    providerId === ACTIVE_PROVIDER_SENTINEL || !providerName.trim()
      ? appDisplayName
      : `${appDisplayName} (${providerName.trim()})`;
  if (!existing.some((m) => m.name.toLowerCase() === base.toLowerCase())) {
    return base;
  }
  let idx = 2;
  while (
    existing.some(
      (m) => m.name.toLowerCase() === `${base} #${idx}`.toLowerCase(),
    )
  ) {
    idx += 1;
  }
  return `${base} #${idx}`;
}

export function makeUniqueMemberId(
  appId: string,
  existing: AdeTeamMember[],
  isTemp = false,
): string {
  const prefix = isTemp ? `temp-${appId}` : appId;
  let idx = existing.filter((m) => m.appId === appId).length + 1;
  const stamp = Date.now().toString(36).slice(-4);
  let candidate = `${prefix}-${idx}-${stamp}`;
  while (existing.some((m) => m.id === candidate)) {
    idx += 1;
    candidate = `${prefix}-${idx}-${stamp}`;
  }
  return candidate;
}

export function createMemberFromCandidate(
  app: AdeAvailableApp,
  provider: AdeProviderOption,
  existing: AdeTeamMember[],
  activeLabel: string,
  opts?: { isTemp?: boolean },
): AdeTeamMember {
  const isTemp = Boolean(opts?.isTemp);
  const resolvedProviderName =
    provider.id === ACTIVE_PROVIDER_SENTINEL || !provider.name.trim()
      ? activeLabel
      : provider.name;
  const name = buildMemberName(
    app.displayName,
    provider.id,
    resolvedProviderName,
    existing,
  );
  return {
    id: makeUniqueMemberId(app.appId, existing, isTemp),
    name,
    appId: app.appId,
    providerId: provider.id,
    providerName: resolvedProviderName,
    providerIcon: provider.icon ?? null,
    isLead: !isTemp && !existing.some((m) => !m.isTemp && m.isLead),
    isTemp,
    agentMd: null,
    personaId: null,
    workspaceDir: null,
  };
}

/** Ensures that whenever permanent members exist, exactly one permanent member is Lead. */
export function ensureSingleLead(members: AdeTeamMember[]): AdeTeamMember[] {
  const chosenIdx = members.findIndex((m) => !m.isTemp && m.isLead);
  const targetIdx =
    chosenIdx >= 0 ? chosenIdx : members.findIndex((m) => !m.isTemp);
  return members.map((m, idx) => ({
    ...m,
    isLead: targetIdx >= 0 && idx === targetIdx,
  }));
}

export function pathBaseName(dir: string): string {
  const trimmed = dir.replace(/[\\/]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return idx >= 0 ? trimmed.slice(idx + 1) || trimmed : trimmed;
}

/**
 * Returns the set of appIds that have more than one distinct provider represented
 * in the provided members/messages/candidates list.
 */
export function computeMultiProviderApps(
  items: Array<{
    appId?: string | null;
    providerId?: string | null;
    providerName?: string | null;
  }>,
): Set<string> {
  const byApp = new Map<string, Set<string>>();
  for (const item of items) {
    if (!item.appId) continue;
    const key = (
      item.providerId ||
      item.providerName ||
      ACTIVE_PROVIDER_SENTINEL
    )
      .trim()
      .toLowerCase();
    let set = byApp.get(item.appId);
    if (!set) {
      set = new Set<string>();
      byApp.set(item.appId, set);
    }
    set.add(key);
  }
  const result = new Set<string>();
  for (const [appId, providers] of byApp) {
    if (providers.size > 1) {
      result.add(appId);
    }
  }
  return result;
}

export interface AgentCandidate {
  key: string;
  app: AdeAvailableApp;
  provider: AdeProviderOption;
  providerLabel: string;
}

export function buildAgentCandidates(
  availableApps: AdeAvailableApp[],
  activeLabel: string,
): AgentCandidate[] {
  const candidates: AgentCandidate[] = [];
  for (const app of availableApps) {
    if (!app.installed) continue;
    for (const provider of app.providers) {
      if (!provider.isolatedSupported) continue;
      const providerLabel =
        provider.id === ACTIVE_PROVIDER_SENTINEL || !provider.name.trim()
          ? activeLabel
          : provider.name;
      candidates.push({
        key: `${app.appId}:${provider.id}`,
        app,
        provider,
        providerLabel,
      });
    }
  }
  return candidates;
}

export function resolveCandidateBySpec(
  spec: string,
  availableApps: AdeAvailableApp[],
  activeLabel: string,
): { app: AdeAvailableApp; provider: AdeProviderOption } | null {
  const cleaned = spec.trim().replace(/^@/, "");
  if (!cleaned) return null;
  const sepIdx = cleaned.indexOf(":");
  const appSpec = (sepIdx >= 0 ? cleaned.slice(0, sepIdx) : cleaned)
    .trim()
    .toLowerCase();
  const providerSpec =
    sepIdx >= 0
      ? cleaned
          .slice(sepIdx + 1)
          .trim()
          .toLowerCase()
      : "";

  const app = availableApps.find(
    (a) =>
      a.installed &&
      (a.appId.toLowerCase() === appSpec ||
        a.cliTool.toLowerCase() === appSpec ||
        a.displayName.toLowerCase() === appSpec),
  );
  if (!app) return null;

  if (!providerSpec) {
    const active =
      app.providers.find((p) => p.id === ACTIVE_PROVIDER_SENTINEL) ??
      app.providers[0];
    return active ? { app, provider: active } : null;
  }

  const provider = app.providers.find(
    (p) =>
      p.isolatedSupported &&
      (p.id.toLowerCase() === providerSpec ||
        p.name.toLowerCase() === providerSpec ||
        (p.id === ACTIVE_PROVIDER_SENTINEL &&
          activeLabel.toLowerCase().includes(providerSpec)) ||
        p.name.toLowerCase().includes(providerSpec)),
  );
  return provider ? { app, provider } : null;
}

/**
 * Separates reasoning text from visible reply content.
 * Prefers explicit backend `thinking`, and also extracts `<think>...</think>` tags
 * emitted inline by some CLI models.
 */
export function extractThinkingAndContent(
  rawContent: string,
  explicitThinking?: string | null,
): { thinking: string; content: string } {
  const trimmedExplicit = explicitThinking?.trim() ?? "";
  let content = rawContent;
  const tagBlocks: string[] = [];

  const leading = content.trimStart();
  if (leading.startsWith("<think>")) {
    const startIdx = content.indexOf("<think>");
    const endIdx = content.indexOf("</think>", startIdx + 7);
    if (endIdx >= 0) {
      const inner = content.slice(startIdx + 7, endIdx).trim();
      if (inner) tagBlocks.push(inner);
      content =
        `${content.slice(0, startIdx)}${content.slice(endIdx + 8)}`.trimStart();
    } else {
      const inner = content.slice(startIdx + 7).trim();
      if (inner) tagBlocks.push(inner);
      content = content.slice(0, startIdx);
    }
  }

  const combinedParts: string[] = [];
  if (trimmedExplicit) combinedParts.push(trimmedExplicit);
  for (const block of tagBlocks) {
    if (!trimmedExplicit || !trimmedExplicit.includes(block)) {
      combinedParts.push(block);
    }
  }

  return {
    thinking: combinedParts.join("\n\n"),
    content,
  };
}

function isMentionBoundaryChar(ch: string | undefined): boolean {
  if (!ch) return true;
  if (/\s/.test(ch)) return true;
  if (/[,.!?:;)\]}>]/.test(ch)) return true;
  if (/[\u3000-\u303F\uFF00-\uFFEF]/.test(ch)) return true;
  return /\p{Script=Han}/u.test(ch);
}

function findTokenSpans(
  lowerHaystack: string,
  lowerToken: string,
): Array<[number, number]> {
  const spans: Array<[number, number]> = [];
  if (lowerToken.length <= 1) return spans;
  let start = 0;
  while (start < lowerHaystack.length) {
    const idx = lowerHaystack.indexOf(lowerToken, start);
    if (idx < 0) break;
    const end = idx + lowerToken.length;
    const prev = idx > 0 ? lowerHaystack[idx - 1] : undefined;
    const prevOk = !prev || !/[A-Za-z0-9_-]/.test(prev);
    const nextOk = isMentionBoundaryChar(lowerHaystack[end]);
    if (prevOk && nextOk) {
      spans.push([idx, end]);
    }
    start = end;
  }
  return spans;
}

function overlapsAny(
  span: [number, number],
  occupied: Array<[number, number]>,
): boolean {
  return occupied.some(([s, e]) => span[0] < e && span[1] > s);
}

/**
 * Extracts inline `@` mentions (e.g. `@Antigravity`, `@Codex`, `@Claude Code (DeepSeek)`,
 * `@codex:OpenAI`) from pasted or submitted text, skipping any app/provider already present
 * in `existingMembers`. Preserves order of appearance.
 */
export function extractInlineTempMembers(
  text: string,
  existingMembers: AdeTeamMember[],
  availableApps: AdeAvailableApp[],
  activeLabel: string,
): AdeTeamMember[] {
  const lower = text.toLowerCase();
  const occupied: Array<[number, number]> = [];
  const existingAppsHit = new Set<string>();

  const sortedExisting = [...existingMembers].sort(
    (a, b) => b.name.length - a.name.length,
  );
  for (const m of sortedExisting) {
    for (const span of findTokenSpans(lower, `@${m.name.toLowerCase()}`)) {
      if (!overlapsAny(span, occupied)) {
        occupied.push(span);
        existingAppsHit.add(m.appId.toLowerCase());
      }
    }
    for (const span of findTokenSpans(lower, `@${m.appId.toLowerCase()}`)) {
      const hasProviderSuffix = lower[span[1]] === ":";
      if (!hasProviderSuffix && !overlapsAny(span, occupied)) {
        occupied.push(span);
        existingAppsHit.add(m.appId.toLowerCase());
      }
    }
  }

  const installedApps = availableApps
    .filter((a) => a.installed)
    .sort((a, b) => b.displayName.length - a.displayName.length);

  const created: Array<{ pos: number; member: AdeTeamMember }> = [];
  const pool: AdeTeamMember[] = [...existingMembers];

  const pushIfNew = (
    pos: number,
    app: AdeAvailableApp,
    provider: AdeProviderOption,
    explicitProvider: boolean,
  ) => {
    if (!explicitProvider && existingAppsHit.has(app.appId.toLowerCase())) {
      return;
    }
    const alreadyInPool = pool.some(
      (m) =>
        m.appId === app.appId &&
        m.providerId === provider.id &&
        (explicitProvider || m.isTemp),
    );
    const alreadyCreated = created.some(
      (c) =>
        c.member.appId === app.appId && c.member.providerId === provider.id,
    );
    if (alreadyInPool || alreadyCreated) return;
    const member = createMemberFromCandidate(app, provider, pool, activeLabel, {
      isTemp: true,
    });
    pool.push(member);
    created.push({ pos, member });
  };

  // Pass A: displayName + explicit provider forms (`@Claude Code (DeepSeek)` / `@Claude Code:DeepSeek`).
  for (const app of installedApps) {
    const dispLower = app.displayName.toLowerCase();
    for (const provider of app.providers) {
      if (!provider.isolatedSupported || !provider.name.trim()) continue;
      const pLower = provider.name.trim().toLowerCase();
      for (const token of [
        `@${dispLower} (${pLower})`,
        `@${dispLower}:${pLower}`,
      ]) {
        for (const span of findTokenSpans(lower, token)) {
          if (!overlapsAny(span, occupied)) {
            occupied.push(span);
            pushIfNew(span[0], app, provider, true);
          }
        }
      }
    }
  }

  // Pass B: bare `@displayName`, `@appId`, `@cliTool` (not followed by `:provider`).
  for (const app of installedApps) {
    const activeProvider =
      app.providers.find((p) => p.id === ACTIVE_PROVIDER_SENTINEL) ??
      app.providers.find((p) => p.isolatedSupported) ??
      app.providers[0];
    if (!activeProvider) continue;
    const keys = new Set([
      app.displayName.toLowerCase(),
      app.appId.toLowerCase(),
      app.cliTool.toLowerCase(),
    ]);
    for (const key of keys) {
      for (const span of findTokenSpans(lower, `@${key}`)) {
        const hasProviderSuffix = lower[span[1]] === ":";
        if (!hasProviderSuffix && !overlapsAny(span, occupied)) {
          occupied.push(span);
          pushIfNew(span[0], app, activeProvider, false);
        }
      }
    }
  }

  // Pass C: compact `@<app|cli|display>:<provider>` tokens.
  const colonRe = /@([A-Za-z0-9_.\-]+):([^\s,.;!?]+)/g;
  let match: RegExpExecArray | null;
  while ((match = colonRe.exec(text)) !== null) {
    const start = match.index;
    const end = start + match[0].length;
    const prev = start > 0 ? text[start - 1] : undefined;
    if (prev && /[A-Za-z0-9_-]/.test(prev)) continue;
    if (overlapsAny([start, end], occupied)) continue;
    const appSpec = match[1].trim().toLowerCase();
    const providerSpec = match[2].trim().toLowerCase();
    const app = installedApps.find(
      (a) =>
        a.appId.toLowerCase() === appSpec ||
        a.cliTool.toLowerCase() === appSpec ||
        a.displayName.toLowerCase() === appSpec,
    );
    if (!app) continue;
    const provider = app.providers.find(
      (p) =>
        p.isolatedSupported &&
        (p.id.toLowerCase() === providerSpec ||
          p.name.toLowerCase() === providerSpec ||
          p.name.toLowerCase().includes(providerSpec)),
    );
    if (!provider) continue;
    occupied.push([start, end]);
    pushIfNew(start, app, provider, true);
  }

  created.sort((a, b) => a.pos - b.pos);
  return created.map((c) => c.member);
}

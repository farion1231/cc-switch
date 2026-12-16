import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";

export type SortField =
  | "default"
  | "name"
  | "repository"
  | "date"
  | "added"
  | "activity"
  | "stars"
  | "forks"
  | "installs"
  | "downloads"
  | "trending"
  | "weekly"
  | "apps";

export interface CatalogEntry<T> {
  item: T;
  name: string;
  repository?: string;
  source?: string;
  npmPackage?: string;
  date?: number;
  added?: number;
  installs?: number;
  downloads?: number;
  trending?: number;
  weekly?: number;
  apps?: number;
  facets?: Record<string, string | string[] | undefined>;
}

interface RepositoryMetrics {
  activityAt?: string;
  stars?: number;
  forks?: number;
}

interface NpmMetrics {
  monthlyDownloads?: number | null;
  weeklyDownloads?: number | null;
  updatedAt?: string | null;
}

interface CatalogPreferences {
  sort: SortField;
  reverse: boolean;
  period: string;
  recentBy: "date" | "added" | "activity";
  filters: Record<string, string>;
}

const EMPTY_METRICS: Record<string, RepositoryMetrics> = {};

const defaultPreferences: CatalogPreferences = {
  sort: "default",
  reverse: false,
  period: "any",
  recentBy: "date",
  filters: {},
};
const collator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});
export const periods = ["any", "7", "30", "90", "365", "older", "unknown"];

export function timestamp(value?: string | number | null): number | undefined {
  if (!value) return undefined;
  const number =
    typeof value === "number"
      ? value < 1e12
        ? value * 1000
        : value
      : Date.parse(value);
  return Number.isFinite(number) && number > 0 ? number : undefined;
}

export function repositoryKey(value?: string | null): string | undefined {
  if (!value) return;
  const source = value
    .trim()
    .replace(/^git\+/, "")
    .replace(/^git@([^:]+):/, "https://$1/");
  try {
    // Require a host for unstructured metadata so local paths stay local.
    const url = new URL(source);
    if (
      !/^(https?:|ssh:|git:)$/i.test(url.protocol) ||
      url.password ||
      (url.username && url.protocol !== "ssh:")
    )
      return;
    const segments = url.pathname.split("/").filter(Boolean);
    const host = url.hostname.toLowerCase().replace(/^www\./, "");
    if (host === "github.com") {
      if (
        segments.length < 2 ||
        ["orgs", "topics", "marketplace", "sponsors"].includes(segments[0])
      )
        return;
      return normalizeRepository(host, segments.slice(0, 2));
    }
    if (host === "gitlab.com") {
      const marker = segments.indexOf("-");
      return normalizeRepository(
        host,
        marker < 0 ? segments : segments.slice(0, marker),
      );
    }
  } catch {
    return undefined;
  }
}

function normalizeRepository(host: string, segments: string[]) {
  const path = segments.join("/").replace(/\.git$/i, "");
  if (
    segments.length < 2 ||
    !path
      .split("/")
      .every((part) => /^[\w.-]+$/.test(part) && part !== "." && part !== "..")
  )
    return undefined;
  const key = `${host}/${path}`;
  return host === "github.com" ? key.toLowerCase() : key;
}

export function skillRepository(skill: {
  repoHost?: string;
  repoOwner?: string;
  repoName?: string;
}) {
  return skill.repoOwner && skill.repoName
    ? normalizeRepository(skill.repoHost || "github.com", [
        ...skill.repoOwner.split("/"),
        skill.repoName,
      ])
    : undefined;
}

export function repositoryLabel(key: string) {
  return key.replace(/^github\.com\//, "");
}

export function sourceHost(value?: string | null): string | undefined {
  if (!value) return;
  try {
    const url = new URL(value);
    return /^https?:$/.test(url.protocol)
      ? url.hostname.toLowerCase()
      : undefined;
  } catch {
    return undefined;
  }
}

export function npmPackage(value?: string) {
  return /^(?:npm:)?((?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*)(?:@[^\s/]+)?$/.exec(
    value ?? "",
  )?.[1];
}

// Only recognize npx's direct package form. Arguments intended for a
// server, local paths, URLs and shell expressions never become a lookup.
export function mcpNpmPackage(command?: string, args?: string[]) {
  const executable = command?.split(/[/\\]/).pop()?.toLowerCase();
  if (!args?.length) return;
  let position = 0;
  if (executable === "cmd" || executable === "cmd.exe") {
    if (!/^\/c$/i.test(args[0]) || !/^npx(?:\.cmd)?$/i.test(args[1] ?? ""))
      return;
    position = 2;
  } else if (executable !== "npx" && executable !== "npx.cmd") {
    return;
  }
  while (args[position] === "-y" || args[position] === "--yes") position++;
  return npmPackage(args[position]);
}

export function facetOptions<T>(entries: CatalogEntry<T>[], facet: string) {
  const counts = new Map<string, number>();
  for (const entry of entries) {
    for (const value of new Set(facetValues(entry, facet))) {
      counts.set(value, (counts.get(value) ?? 0) + 1);
    }
  }
  return [...counts].sort(([a], [b]) => collator.compare(a, b));
}

function facetValues<T>(entry: CatalogEntry<T>, facet: string): string[] {
  const value =
    facet === "repository"
      ? (entry.repository ?? entry.source)
      : entry.facets?.[facet];
  return Array.isArray(value) ? value : value ? [value] : [];
}

export function catalogValue<T>(
  entry: CatalogEntry<T>,
  field: SortField,
  metrics: Record<string, RepositoryMetrics>,
): string | number | undefined {
  const repo = entry.repository ? metrics[entry.repository] : undefined;
  switch (field) {
    case "default":
      return undefined;
    case "name":
      return entry.name;
    case "repository": {
      const key = entry.repository ?? entry.source;
      return key ? repositoryLabel(key) : undefined;
    }
    case "activity":
      return timestamp(repo?.activityAt);
    case "stars":
      return repo?.stars;
    case "forks":
      return repo?.forks;
    default:
      return entry[field];
  }
}

export function selectCatalogEntries<T>(
  entries: CatalogEntry<T>[],
  preferences: CatalogPreferences,
  metrics: Record<string, RepositoryMetrics> = {},
  now = Date.now(),
): CatalogEntry<T>[] {
  const { sort, reverse, period, recentBy, filters } = preferences;
  const filterEntries = Object.entries(filters);
  const cutoff = now - Number(period === "older" ? 365 : period) * 86_400_000;
  const filtered = entries.filter((entry) => {
    if (
      filterEntries.some(
        ([key, selected]) => !facetValues(entry, key).includes(selected),
      )
    )
      return false;
    if (period === "any") return true;
    const date = catalogValue(entry, recentBy, metrics);
    if (period === "unknown") return date === undefined;
    return (
      typeof date === "number" &&
      (period === "older" ? date < cutoff : date >= cutoff)
    );
  });
  if (sort === "default") return filtered;

  const ascending =
    sort === "name" || sort === "repository" || sort === "trending";
  const direction = ascending === reverse ? -1 : 1;
  return filtered
    .map((entry) => ({ entry, value: catalogValue(entry, sort, metrics) }))
    .sort((a, b) => {
      if (a.value === undefined && b.value !== undefined) return 1;
      if (b.value === undefined && a.value !== undefined) return -1;
      const order =
        typeof a.value === "number" && typeof b.value === "number"
          ? a.value - b.value
          : typeof a.value === "string" && typeof b.value === "string"
            ? collator.compare(a.value, b.value)
            : 0;
      return order * direction || collator.compare(a.entry.name, b.entry.name);
    })
    .map(({ entry }) => entry);
}

function loadPreferences(key: string): CatalogPreferences {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "null");
    if (
      saved &&
      typeof saved.sort === "string" &&
      periods.includes(saved.period) &&
      ["date", "added", "activity"].includes(saved.recentBy) &&
      saved.filters &&
      typeof saved.filters === "object"
    ) {
      return { ...defaultPreferences, ...saved };
    }
  } catch {
    // The controls still work when browser storage is unavailable.
  }
  return defaultPreferences;
}

interface CatalogOptions {
  scope: string;
  sortFields: SortField[];
  dateFields?: CatalogPreferences["recentBy"][];
  facets?: string[];
  enabled?: boolean;
}

export const repositorySorts: SortField[] = ["stars", "forks", "activity"];

export function useCatalog<T>(
  entries: CatalogEntry<T>[],
  options: CatalogOptions,
) {
  const { scope, sortFields, facets = [], enabled = true } = options;
  const dateFields = options.dateFields ?? ["activity"];
  const storageKey = `cc-switch.catalog.${scope}`;
  const [byScope, setByScope] = useState<Record<string, CatalogPreferences>>(
    {},
  );
  const saved = useMemo(() => loadPreferences(storageKey), [storageKey]);
  const current = byScope[scope] ?? saved;
  const sort = sortFields.includes(current.sort) ? current.sort : "default";
  const recentBy = dateFields.includes(current.recentBy)
    ? current.recentBy
    : dateFields[0];
  const filters = Object.fromEntries(
    Object.entries(current.filters).filter(
      ([facet, value]) => facets.includes(facet) && typeof value === "string",
    ),
  );
  const preferences = { ...current, sort, recentBy, filters };
  const repositoryKeys = useMemo(
    () =>
      [
        ...new Set(
          entries.flatMap(({ repository }) =>
            repository && /^(github|gitlab)\.com\//.test(repository)
              ? [repository]
              : [],
          ),
        ),
      ].sort(),
    [entries],
  );
  const needsPublic =
    repositorySorts.includes(sort) ||
    (preferences.period !== "any" && recentBy === "activity");
  const query = useQuery({
    queryKey: ["catalog-repo-metrics", repositoryKeys],
    queryFn: () =>
      invoke<Record<string, RepositoryMetrics>>(
        "get_catalog_repository_metrics",
        { repositories: repositoryKeys },
      ),
    enabled: enabled && needsPublic && repositoryKeys.length > 0,
    staleTime: 15 * 60_000,
    gcTime: 30 * 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const npmKeys = useMemo(
    () =>
      [
        ...new Set(
          entries.flatMap((entry) =>
            entry.npmPackage ? [entry.npmPackage] : [],
          ),
        ),
      ].sort(),
    [entries],
  );
  const needsNpm =
    sort === "downloads" ||
    sort === "weekly" ||
    sort === "date" ||
    (preferences.period !== "any" && recentBy === "date");
  const npm = useQuery({
    queryKey: ["catalog-npm-metrics", npmKeys],
    queryFn: () =>
      invoke<Record<string, NpmMetrics>>("get_catalog_npm_metrics", {
        packages: npmKeys,
      }),
    enabled: enabled && needsNpm && npmKeys.length > 0,
    staleTime: 30 * 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const resolvedEntries = useMemo(
    () =>
      !npm.data
        ? entries
        : entries.map((entry) => {
            const metrics = entry.npmPackage
              ? npm.data[entry.npmPackage]
              : undefined;
            return !metrics
              ? entry
              : {
                  ...entry,
                  date: entry.date ?? timestamp(metrics.updatedAt),
                  downloads:
                    entry.downloads ?? metrics.monthlyDownloads ?? undefined,
                  weekly: entry.weekly ?? metrics.weeklyDownloads ?? undefined,
                };
          }),
    [entries, npm.data],
  );
  const metrics = query.data ?? EMPTY_METRICS;
  const loading =
    enabled &&
    ((needsPublic && query.isFetching) || (needsNpm && npm.isFetching));
  const metadataFields = new Set<SortField>();
  if (sort !== "default" && sort !== "name") metadataFields.add(sort);
  if (preferences.period !== "any") metadataFields.add(recentBy);
  let knownValues = 0;
  let missingValues = 0;
  if (!loading) {
    for (const field of metadataFields) {
      for (const entry of resolvedEntries) {
        if (catalogValue(entry, field, metrics) === undefined) missingValues++;
        else knownValues++;
      }
    }
  }
  const coverage = missingValues
    ? knownValues
      ? "partial"
      : "unavailable"
    : null;
  const stateKey = JSON.stringify(preferences);
  const waitingForDates =
    preferences.period !== "any" &&
    ((recentBy === "activity" && query.isFetching) ||
      (recentBy === "date" && npm.isFetching));
  const rows = useMemo(
    () =>
      waitingForDates
        ? []
        : selectCatalogEntries(resolvedEntries, preferences, metrics),
    // The serialized key includes every value that affects filtered results.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [resolvedEntries, stateKey, query.data, waitingForDates],
  );
  const set = (patch: Partial<CatalogPreferences>) => {
    const next = { ...preferences, ...patch };
    setByScope((prev) => ({ ...prev, [scope]: next }));
    try {
      localStorage.setItem(storageKey, JSON.stringify(next));
    } catch {
      /* Optional persistence. */
    }
  };
  const clear = () => set({ period: "any", filters: {} });
  return {
    entries: resolvedEntries,
    rows,
    preferences,
    sortFields,
    dateFields,
    facets,
    filtersActive:
      preferences.period !== "any" || Object.keys(filters).length > 0,
    stateKey,
    metrics,
    loading,
    coverage,
    set,
    clear,
  };
}

export type CatalogController<T> = ReturnType<typeof useCatalog<T>>;

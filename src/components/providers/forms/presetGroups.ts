import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import {
  PRESET_FAMILIES,
  PRESET_REGION_KEYS,
  PRESET_VERSION_KEYS,
  type PresetFamilyId,
  type PresetFamilyInfo,
  type PresetPlanKey,
  type PresetRegionKey,
  type PresetVersionKey,
} from "@/config/presetFamilies";
import { PRESET_SEARCH_ALIASES } from "@/config/presetSearchAliases";
import { PRESET_SORT_WEIGHTS } from "@/config/presetSortOrder";
import { providerNeedsRouting } from "@/utils/providerCapabilities";
import type { AnyPreset, PresetEntry } from "./ProviderPresetSelector";

type Translate = (key: string) => unknown;

/**
 * 添加供应商时左侧的分类（v7）：只在显示时按预设现有字段推算，不改 `category`
 * （很多行为依赖它）。
 */
export type PresetGroup =
  | "login"
  | "vendor"
  | "thirdparty"
  | "cloud"
  | "local"
  | "plugin";

export const PRESET_GROUP_ORDER: PresetGroup[] = [
  "login",
  "vendor",
  "thirdparty",
  "cloud",
  "local",
  "plugin",
];

type PresetFields = AnyPreset & {
  websiteUrl?: string;
  requiresOAuth?: boolean;
  providerType?: string;
  apiFormat?: string;
};

export function presetGroup(preset: AnyPreset): PresetGroup {
  const p = preset as PresetFields;
  if (p.category === "official" || p.requiresOAuth || p.providerType) {
    return "login";
  }
  switch (p.category) {
    case "cn_official":
      return "vendor";
    case "cloud_provider":
      return "cloud";
    case "local":
      return "local";
    case "omo":
    case "omo-slim":
      return "plugin";
    default:
      return "thirdparty";
  }
}

/** 网址的主机名（去掉 www.） */
export function presetDomain(preset: AnyPreset): string {
  const url = (preset as PresetFields).websiteUrl;
  if (!url) return "";
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

const DOMAIN_PREFIXES =
  /^(www|api|platform|open|console|cloud|dashboard|app)\./;
const DOMAIN_SUFFIXES =
  /(\.(com|cn|ai|io|net|org|dev|app|top|xyz|cc|co|me|tech|site|pro|vip|us|hk|jp))+$/;

/** 域名主体：去掉 www/api 等前缀和 .com/.cn 等后缀，免得搜「com」「api」全命中 */
export function domainBody(domain: string): string {
  return domain.replace(DOMAIN_PREFIXES, "").replace(DOMAIN_SUFFIXES, "");
}

export function presetDisplayName(preset: AnyPreset, t: Translate): string {
  return preset.nameKey ? String(t(preset.nameKey)) : preset.name;
}

/**
 * 每个词都要出现在 `texts` 里；带点的词（「kimi.ai」「z.ai」）也可以命中完整域名。
 * 域名平时只比主体，免得「com」「api」全命中。
 */
function fieldsMatch(
  query: string,
  texts: string[],
  domains: string[] = [],
): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const haystack = texts.join(" ").toLowerCase();
  const hosts = domains.filter(Boolean).map((domain) => domain.toLowerCase());
  return needle
    .split(/\s+/)
    .every(
      (part) =>
        part.length > 0 &&
        (haystack.includes(part) ||
          (part.includes(".") && hosts.some((host) => host.includes(part)))),
    );
}

export function presetMatches(
  entry: PresetEntry,
  query: string,
  t: Translate,
): boolean {
  const domain = presetDomain(entry.preset);
  return fieldsMatch(
    query,
    [
      presetDisplayName(entry.preset, t),
      entry.preset.name,
      domainBody(domain),
      PRESET_SEARCH_ALIASES[entry.preset.name] ?? "",
    ],
    [domain],
  );
}

// ─── 厂商 / 版本：同一家的多个版本在第 1 步合成一行 ────────────────────────────

/** 第 1 步的一行：一个预设，或者同一家的几个版本（按预设文件里的顺序） */
export interface PresetRowItem {
  key: string;
  /** 只有真有多个版本时才有 */
  family?: PresetFamilyId;
  versions: PresetEntry[];
}

/** 把同一 `family` 的预设合成一行；只剩一个版本的照旧单独一行 */
export function groupPresetRows(entries: PresetEntry[]): PresetRowItem[] {
  const byFamily = new Map<PresetFamilyId, PresetEntry[]>();
  for (const entry of entries) {
    const family = entry.preset.family;
    if (family) byFamily.set(family, [...(byFamily.get(family) ?? []), entry]);
  }
  const rows: PresetRowItem[] = [];
  const done = new Set<PresetFamilyId>();
  for (const entry of entries) {
    const family = entry.preset.family;
    const versions = family ? byFamily.get(family) : undefined;
    if (family && versions && versions.length > 1) {
      if (done.has(family)) continue;
      done.add(family);
      rows.push({
        key: `family:${family}`,
        family,
        versions: sortFamilyVersions(family, versions),
      });
    } else {
      rows.push({ key: entry.id, versions: [entry] });
    }
  }
  return rows;
}

/** 选中的预设所在的那一家（含它自己）；没有别的版本时只有它自己 */
export function presetVersions(
  entries: PresetEntry[],
  entry: PresetEntry,
): PresetEntry[] {
  const family = entry.preset.family;
  if (!family) return [entry];
  const versions = entries.filter((item) => item.preset.family === family);
  return versions.length > 1 ? sortFamilyVersions(family, versions) : [entry];
}

/**
 * 排版本：先按套餐（PRESET_FAMILIES 里的 planOrder，没列到的按文件里第一次出现的顺序），
 * 再按端点版本（versionOrder），同一套餐/版本里再按地区（先国内后海外）；
 * 都没写的保持文件顺序。
 */
function sortFamilyVersions(
  family: PresetFamilyId,
  versions: PresetEntry[],
): PresetEntry[] {
  const info = PRESET_FAMILIES[family] as PresetFamilyInfo;
  const listed: readonly string[] = info.planOrder ?? [];
  const plans: string[] = [...listed];
  for (const entry of versions) {
    const plan = entry.preset.planKey;
    if (plan && !plans.includes(plan)) plans.push(plan);
  }
  const versionListed: readonly string[] = info.versionOrder ?? [];
  const versionKeys: string[] = [...versionListed];
  for (const entry of versions) {
    const version = entry.preset.versionKey;
    if (version && !versionKeys.includes(version)) versionKeys.push(version);
  }
  const planRank = (entry: PresetEntry) => {
    const plan = entry.preset.planKey;
    return plan ? plans.indexOf(plan) : plans.length;
  };
  const versionRank = (entry: PresetEntry) => {
    const version = entry.preset.versionKey;
    return version ? versionKeys.indexOf(version) : versionKeys.length;
  };
  const regionRank = (entry: PresetEntry) => {
    const region = entry.preset.regionKey;
    return region ? PRESET_REGION_KEYS.indexOf(region) : -1;
  };
  return [...versions].sort(
    (a, b) =>
      planRank(a) - planRank(b) ||
      versionRank(a) - versionRank(b) ||
      regionRank(a) - regionRank(b),
  );
}

/** 从厂商行进入表单时选中的默认预设：优先 family 配置的 defaultVersionKey，否则第一个 */
export function defaultFamilyPreset(versions: PresetEntry[]): PresetEntry {
  const family = versions[0]?.preset.family;
  const defaultVersion = family
    ? (PRESET_FAMILIES[family] as PresetFamilyInfo).defaultVersionKey
    : undefined;
  if (defaultVersion) {
    const preferred = versions.find(
      (entry) => entry.preset.versionKey === defaultVersion,
    );
    if (preferred) return preferred;
  }
  return versions[0];
}

export function familyDisplayName(family: PresetFamilyId, t: Translate) {
  const info: PresetFamilyInfo = PRESET_FAMILIES[family];
  return info.nameKey ? String(t(info.nameKey)) : info.name;
}

export function presetRowName(row: PresetRowItem, t: Translate): string {
  return row.family
    ? familyDisplayName(row.family, t)
    : presetDisplayName(row.versions[0].preset, t);
}

export function presetPlanLabel(plan: PresetPlanKey, t: Translate): string {
  return String(t(`providerPreset.plan.${plan}`));
}

export function presetRegionLabel(
  region: PresetRegionKey,
  t: Translate,
): string {
  return String(t(`providerPreset.region.${region}`));
}

export function presetVersionKeyLabel(
  version: PresetVersionKey,
  t: Translate,
): string {
  return String(t(`providerPreset.version.${version}`));
}

/** 版本标签「套餐 · 端点版本 · 地区」（「Coding subscription · V2」）；都没写的用域名 */
export function presetVersionLabel(entry: PresetEntry, t: Translate): string {
  const { planKey, versionKey, regionKey } = entry.preset;
  const parts = [
    planKey ? presetPlanLabel(planKey, t) : "",
    versionKey ? presetVersionKeyLabel(versionKey, t) : "",
    regionKey ? presetRegionLabel(regionKey, t) : "",
  ].filter(Boolean);
  if (parts.length > 0) return parts.join(" · ");
  return presetDomain(entry.preset) || presetDisplayName(entry.preset, t);
}

export type PresetDimension = "plan" | "version" | "region";

type PresetGridDimension =
  | { key: "plan"; values: PresetPlanKey[] }
  | { key: "version"; values: PresetVersionKey[] }
  | { key: "region"; values: PresetRegionKey[] };

/**
 * 第 2 步怎么选版本：
 * - `single`：版本只在一个维度（套餐 / 端点版本 / 地区）上不同，或都没写维度、
 *   用域名区分 → 一个分段控件，按钮只写变化的那一维（`dimension` 为 null 时写完整标签）；
 * - `grid`：两个及以上维度都在变，而且恰好构成完整网格 → 每个维度一行分段控件；
 * - `list`：其余（缺格子、标签重复等）→ 下拉，列出完整标签。
 */
export type PresetVersionLayout =
  | { kind: "single"; dimension: PresetDimension | null }
  | { kind: "grid"; dimensions: PresetGridDimension[] }
  | { kind: "list" };

function distinct<T>(values: T[]): T[] {
  return values.filter((value, index) => values.indexOf(value) === index);
}

/** `versions` 需已排好序（presetVersions / groupPresetRows 的结果） */
export function presetVersionLayout(
  versions: PresetEntry[],
): PresetVersionLayout {
  const planOf = versions.map((entry) => entry.preset.planKey);
  const versionOf = versions.map((entry) => entry.preset.versionKey);
  const regionOf = versions.map((entry) => entry.preset.regionKey);
  const plans = distinct(planOf);
  const versionKeys = distinct(versionOf).sort(
    (a, b) =>
      (a ? PRESET_VERSION_KEYS.indexOf(a) : -1) -
      (b ? PRESET_VERSION_KEYS.indexOf(b) : -1),
  );
  const regions = distinct(regionOf).sort(
    (a, b) =>
      (a ? PRESET_REGION_KEYS.indexOf(a) : -1) -
      (b ? PRESET_REGION_KEYS.indexOf(b) : -1),
  );
  const unique = (values: unknown[]) =>
    distinct(values).length === versions.length;

  const dimensions = [
    { key: "plan" as const, values: plans },
    { key: "version" as const, values: versionKeys },
    { key: "region" as const, values: regions },
  ].filter((dimension) => dimension.values.length > 1);

  if (dimensions.length >= 2) {
    if (dimensions.some((dimension) => dimension.values.includes(undefined))) {
      return { kind: "list" };
    }
    const total = dimensions.reduce(
      (count, dimension) => count * dimension.values.length,
      1,
    );
    const cells = new Set(
      versions.map((entry) =>
        [
          entry.preset.planKey,
          entry.preset.versionKey,
          entry.preset.regionKey,
        ].join("|"),
      ),
    );
    if (total !== versions.length || cells.size !== versions.length) {
      return { kind: "list" };
    }
    return {
      kind: "grid",
      dimensions: dimensions as PresetGridDimension[],
    };
  }
  if (dimensions.length === 1) {
    const dimension = dimensions[0];
    if (dimension.values.includes(undefined)) return { kind: "list" };
    const values =
      dimension.key === "plan"
        ? planOf
        : dimension.key === "version"
          ? versionOf
          : regionOf;
    return unique(values)
      ? { kind: "single", dimension: dimension.key }
      : { kind: "list" };
  }
  // 各维度都没变化：靠域名区分（SudoCode）；连域名都一样就只能下拉
  return unique(versions.map((entry) => presetDomain(entry.preset)))
    ? { kind: "single", dimension: null }
    : { kind: "list" };
}

export function presetDimensionValue(
  preset: PresetEntry["preset"],
  dimension: PresetDimension,
): string | undefined {
  if (dimension === "plan") return preset.planKey;
  if (dimension === "version") return preset.versionKey;
  return preset.regionKey;
}

export function presetDimensionLabel(
  dimension: PresetDimension | null,
  t: Translate,
): string {
  if (dimension === "plan") return String(t("providerPreset.planLabel"));
  if (dimension === "region") return String(t("providerPreset.regionLabel"));
  return String(t("providerPreset.versionLabel"));
}

export function presetDimensionValueLabel(
  dimension: PresetDimension,
  value: string,
  t: Translate,
): string {
  if (dimension === "plan") {
    return presetPlanLabel(value as PresetPlanKey, t);
  }
  if (dimension === "version") {
    return presetVersionKeyLabel(value as PresetVersionKey, t);
  }
  return presetRegionLabel(value as PresetRegionKey, t);
}

/** 分段控件按钮上的字：只写变化的那一维 */
export function presetVersionShortLabel(
  entry: PresetEntry,
  dimension: PresetDimension | null,
  t: Translate,
): string {
  if (dimension) {
    const value = presetDimensionValue(entry.preset, dimension);
    if (value) return presetDimensionValueLabel(dimension, value, t);
  }
  return presetVersionLabel(entry, t);
}

/**
 * 搜索一行。返回 null 表示不匹配；`versions` 是命中的版本下标，空数组表示整家命中。
 * 顺序照画板：家名 / 主域名命中算整家；否则逐个版本比版本名、版本标签和它自己的域名
 * （kimi.ai、z.ai 这类只属于海外站的域名落到那个版本上）；都没中再看别名，算整家。
 */
export function matchPresetRow(
  row: PresetRowItem,
  query: string,
  t: Translate,
): { versions: number[] } | null {
  if (!query.trim()) return { versions: [] };
  if (!row.family) {
    return presetMatches(row.versions[0], query, t) ? { versions: [] } : null;
  }
  const mainDomain = presetDomain(row.versions[0].preset);
  if (
    fieldsMatch(
      query,
      [familyDisplayName(row.family, t), domainBody(mainDomain)],
      [mainDomain],
    )
  ) {
    return { versions: [] };
  }
  const hits: number[] = [];
  row.versions.forEach((entry, index) => {
    const domain = presetDomain(entry.preset);
    const ownDomain = domain && domain !== mainDomain ? domain : "";
    if (
      fieldsMatch(
        query,
        [
          presetDisplayName(entry.preset, t),
          entry.preset.name,
          presetVersionLabel(entry, t),
          domainBody(ownDomain),
        ],
        [ownDomain],
      )
    ) {
      hits.push(index);
    }
  });
  if (hits.length > 0) return { versions: hits };
  return row.versions.some((entry) => presetMatches(entry, query, t))
    ? { versions: [] }
    : null;
}

// ─── 「全部」按分类分段 ──────────────────────────────────────────────────────

/** 一行的分类：合成的行看第一个版本（同一家的版本分类一致） */
export function presetRowGroup(row: PresetRowItem): PresetGroup {
  return presetGroup(row.versions[0].preset);
}

/**
 * 「全部」按左侧分类分段（账号登录 → 模型厂商 → 第三方平台 → 云服务商 → 本地 → 插件配置），
 * 段内保持传入的顺序（已按名称排）；空段不出现。
 */
export function sectionPresetRows<T extends { row: PresetRowItem }>(
  items: T[],
): { group: PresetGroup; items: T[] }[] {
  return PRESET_GROUP_ORDER.map((group) => ({
    group,
    items: items.filter((item) => presetRowGroup(item.row) === group),
  })).filter((section) => section.items.length > 0);
}

// ─── 按名称排：中文名按拼音首字母插进字母序（火山引擎排在 H）────────────────────

const collator = new Intl.Collator(["zh-Hans-u-co-pinyin", "en"], {
  sensitivity: "base",
  numeric: true,
});
const PINYIN_LETTERS = "abcdefghjklmnopqrstwxyz";
const PINYIN_BOUNDARIES = "阿八嚓哒妸发旮哈讥咔垃痳拏噢妑七呥扨它穵夕丫帀";
const HAN = /[㐀-鿿]/;

function sortKey(name: string): string {
  const first = name.charAt(0);
  if (!HAN.test(first)) return name.toLowerCase();
  let letter = "z";
  for (let i = PINYIN_BOUNDARIES.length - 1; i >= 0; i -= 1) {
    if (collator.compare(PINYIN_BOUNDARIES[i], first) <= 0) {
      letter = PINYIN_LETTERS[i];
      break;
    }
  }
  return `${letter}${name}`;
}

function sortByName<T>(
  items: T[],
  nameOf: (item: T) => string,
  weightOf: (item: T) => number,
): T[] {
  return items
    .map((item) => ({
      item,
      weight: weightOf(item),
      key: sortKey(nameOf(item)),
    }))
    .sort((a, b) => a.weight - b.weight || collator.compare(a.key, b.key))
    .map(({ item }) => item);
}

/** 排序权重见 `PRESET_SORT_WEIGHTS`；分段在排序之后，所以权重在各自分类里生效 */
function presetSortWeight(preset: AnyPreset): number {
  return PRESET_SORT_WEIGHTS[preset.name] ?? 0;
}

export function sortPresetsByName(
  entries: PresetEntry[],
  t: Translate,
): PresetEntry[] {
  return sortByName(
    entries,
    (entry) => presetDisplayName(entry.preset, t),
    (entry) => presetSortWeight(entry.preset),
  );
}

export function sortPresetRowsByName<T extends { row: PresetRowItem }>(
  items: T[],
  t: Translate,
): T[] {
  return sortByName(
    items,
    (item) => presetRowName(item.row, t),
    (item) => presetSortWeight(item.row.versions[0].preset),
  );
}

/** 预设需要经过路由才能用（托管 OAuth、要转换格式的） */
export function presetNeedsRouting(
  appId: AppId | undefined,
  entry: PresetEntry,
): boolean {
  if (!appId) return false;
  const p = entry.preset as PresetFields;
  const provider = {
    id: entry.id,
    name: p.name,
    settingsConfig: (p as { settingsConfig?: Record<string, unknown> })
      .settingsConfig as Provider["settingsConfig"],
    category: p.category,
    meta: {
      ...(p.apiFormat ? { apiFormat: p.apiFormat } : {}),
      ...(p.providerType ? { providerType: p.providerType } : {}),
    },
  } as Provider;
  try {
    return providerNeedsRouting(appId, provider);
  } catch {
    return false;
  }
}

/** 合成的一行只有所有版本都要路由时才挂「需要路由」 */
export function presetRowNeedsRouting(
  appId: AppId | undefined,
  row: PresetRowItem,
): boolean {
  return row.versions.every((entry) => presetNeedsRouting(appId, entry));
}

/** 账号登录类的副行：用哪家的账号登录 */
export function loginAccountKey(
  appId: AppId | undefined,
  preset: AnyPreset,
): string {
  const type = (preset as PresetFields).providerType;
  if (type === "github_copilot") return "github";
  if (type === "codex_oauth") return "chatgpt";
  if (type === "xai_oauth") return "xai";
  switch (appId) {
    case "codex":
      return "chatgpt";
    case "gemini":
    case "agy":
      return "google";
    case "grokbuild":
      return "xai";
    case "kimi":
      return "kimi";
    case "copilot":
      return "github";
    case "dsh":
      return "deepseek";
    case "workbuddy":
      return "workbuddy";
    case "codebuddy":
      return "codebuddy";
    case "qoder":
      return "qoder";
    default:
      return "claude";
  }
}

/**
 * Claude 各档位可选代数。
 *
 * 列表只写「代数」本身（如 `5-5`、`4-6`），完整模型 ID 由用户已填的值推导：
 * 保留了网关前缀（`anthropic/`）和该站点用的是连字符还是点号
 * （`claude-sonnet-5-5` vs `claude-sonnet-5.5`）。
 *
 * 顺序是新到旧：下拉里第一项是当前这一档的最新代数。
 */
export type ClaudeModelRole = "sonnet" | "opus" | "fable" | "haiku";

export interface ClaudeModelGeneration {
  /** 代数，同时是显示文案：`5-5` 显示为 `5.5`。 */
  value: string;
  label: string;
}

const generations = (
  values: Array<[value: string, label: string]>,
): ClaudeModelGeneration[] =>
  values.map(([value, label]) => ({ value, label }));

export const CLAUDE_MODEL_GENERATIONS: Record<
  ClaudeModelRole,
  ClaudeModelGeneration[]
> = {
  sonnet: generations([
    ["5-5", "5.5"],
    ["5", "5"],
    ["4-6", "4.6"],
    ["4-5", "4.5"],
    ["4", "4"],
  ]),
  opus: generations([
    ["5-5", "5.5"],
    ["5", "5"],
    ["4-8", "4.8"],
    ["4-7", "4.7"],
    ["4-6", "4.6"],
    ["4-5", "4.5"],
  ]),
  fable: generations([
    ["5-1", "5.1"],
    ["5", "5"],
  ]),
  haiku: generations([
    ["5-5", "5.5"],
    ["4-5", "4.5"],
    ["4", "4"],
  ]),
};

/**
 * 从当前模型值里认出代数；认不出（自定义 ID）时返回 undefined。
 *
 * 返回原始代数（`5-5`），不要求在 [`CLAUDE_MODEL_GENERATIONS`] 列表里：
 * 下拉框允许直接填写列表外的代数，回显时也要能显示出来。
 */
export function detectGeneration(
  model: string,
  role: ClaudeModelRole,
): string | undefined {
  const base = model.trim().toLowerCase();
  if (!base) return undefined;
  const roleIndex = base.indexOf(role);
  if (roleIndex < 0) return undefined;

  const rest = base.slice(roleIndex + role.length);
  // 版本号最多两段；`claude-sonnet-4-20250514` 里第二段是日期，不是次版本。
  const match = /^[-._]?(\d+)(?:[-._](\d+))?/.exec(rest);
  if (!match) return undefined;

  const major = match[1];
  const minor = match[2]?.length === 8 ? undefined : match[2];
  return minor ? `${major}-${minor}` : major;
}

/**
 * 换上所选代数，保留前缀与分隔符风格。
 *
 * - `anthropic/claude-haiku-4.5` + `5-5` → `anthropic/claude-haiku-5.5`
 * - `claude-sonnet-4` + `5-5` → `claude-sonnet-5-5`
 * - 空值或认不出角色关键词 → `claude-<role>-<value>`
 */
export function applyGeneration(
  model: string,
  role: ClaudeModelRole,
  generation: string,
): string {
  const trimmed = model.trim();
  const lower = trimmed.toLowerCase();
  const roleIndex = lower.indexOf(role);

  if (roleIndex >= 0) {
    const prefix = trimmed.slice(0, roleIndex);
    const rest = lower.slice(roleIndex + role.length);
    const usesDots = /^[-._]\d+\.\d+/.test(rest);
    const suffix = usesDots ? generation.replace(/-/g, ".") : generation;
    return `${prefix}${trimmed.slice(roleIndex, roleIndex + role.length)}-${suffix}`;
  }

  return `claude-${role}-${generation}`;
}

import type { AnnualBadgeId } from "../../annualReportTypes";

/** 徽章印章上的汉字，所有语言相同；只作装饰，读屏应忽略。徽章页和海报共用 */
export const BADGE_SEALS: Record<AnnualBadgeId, string> = {
  token_whale: "鲸",
  active_days: "勤",
  daily_streak: "连",
  week_regular: "周",
  output_master: "笔",
  cache_master: "炼",
  peak_day: "焰",
  model_sommelier: "品",
  model_taster: "尝",
  tool_hopper: "换",
  multi_tool_day: "叠",
  frugal_mix: "算",
  weekend_warrior: "末",
  night_owl: "枭",
  early_bird: "早",
  terminal_ninja: "刃",
  commit_crafter: "签",
  test_runner: "测",
  steady_hand: "稳",
  green_build: "通",
  hive_mind: "影",
  skill_collector: "谱",
  mcp_conductor: "插",
};

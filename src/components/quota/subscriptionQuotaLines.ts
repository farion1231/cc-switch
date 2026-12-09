import type { TFunction } from "i18next";

/**
 * 档名的文案表（官方订阅、Token Plan、脚本结果里按档名给的档共用）。档位怎么分组、卡片上
 * 哪几档合成一行是后端的展示模型定的，这里只把档名写成当前语言的文字。
 */
/** 已知 tier 名称的显示映射（官方订阅 + Token Plan 共用） */
export const TIER_I18N_KEYS: Record<string, string> = {
  five_hour: "subscription.fiveHour",
  seven_day: "subscription.sevenDay",
  seven_day_fable: "subscription.sevenDayFable",
  seven_day_opus: "subscription.sevenDayOpus",
  seven_day_sonnet: "subscription.sevenDaySonnet",
  // Codex 免费方案的次要窗口是 30 天（付费方案为 7 天）
  "30_day": "subscription.thirtyDay",
  // Gemini 模型分类
  gemini_pro: "subscription.geminiPro",
  gemini_flash: "subscription.geminiFlash",
  gemini_flash_lite: "subscription.geminiFlashLite",
  // Antigravity：Gemini 一组、Claude 和 GPT 一组，各有 5 小时和每周两档；Pro 档另有 Argon 每周
  agy_gemini_five_hour: "subscription.agyGeminiFiveHour",
  agy_gemini_weekly: "subscription.agyGeminiWeekly",
  agy_gemini_argon_weekly: "subscription.agyGeminiArgonWeekly",
  agy_third_party_five_hour: "subscription.agyThirdPartyFiveHour",
  agy_third_party_weekly: "subscription.agyThirdPartyWeekly",
  // Token Plan（five_hour 已在上方官方映射中）
  weekly_limit: "subscription.sevenDay",
  // 火山方舟 Agent Plan / Coding Plan 的月窗口
  monthly: "subscription.monthly",
  kimi_monthly_total: "subscription.kimiMonthlyTotal",
  kimi_monthly_code: "subscription.kimiMonthlyCode",
  // Grok credit 额度的兜底窗口（重置距离可识别时归入 weekly_limit/monthly）
  credits: "subscription.credits",
  // GitHub Copilot
  premium: "subscription.copilotPremium",
};

/** 这个档名有没有自己的文案（没有的照原样写档名） */
export const isKnownTierName = (name: string) => name in TIER_I18N_KEYS;

export function tierLabel(t: TFunction, name: string): string {
  const key = TIER_I18N_KEYS[name];
  return key ? t(key) : name;
}

/** 卡片合并行里的短档名（`subscription.short.*`，英日用缩写） */
export function tierShortLabel(t: TFunction, name: string): string {
  const key = TIER_I18N_KEYS[name];
  return key ? t(key.replace("subscription.", "subscription.short.")) : name;
}

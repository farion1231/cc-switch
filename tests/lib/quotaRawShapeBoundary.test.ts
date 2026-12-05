import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

// 「原始额度结果 → 要画什么」只在后端写一遍（`services/quota/view.rs` 的展示模型）。
// 主窗口拿模型排版、写文字，不再读原始结果的形状（档名怎么分组、已用百分比怎么取整、
// 凭据状态算哪种失败、Copilot / CodeBuddy / WorkBuddy 的负载里哪一项是什么）。
//
// 迁移已经做完：卡片、授权中心账号行、托盘画的额度都来自展示模型。下面这张名单是「还读
// 原始形状、但不是在画卡片 / 账号行额度」的文件，只许变短。
// - 名单之外的文件出现原始形状的记号：过不了——用展示模型（`@/lib/query/quotaView`、
//   `components/quota/presentationViews`），缺什么给后端的模型加；
// - 名单里的文件不再读了：也过不了——把它从名单里删掉，这张表才一直是真的。

const SRC = path.resolve(__dirname, "../../src");

/**
 * 原始额度结果的记号：类型名（含把原始结果摊平带出来的「测试」返回类型），和只有原始结果
 * 才有的字段名：独有的名字按整词认（解构、下标取值一样算）；`tiers` / `expiries`
 * 这两个展示模型这边也当局部变量名用，只认取字段（`.tiers`）和解构
 * （`const { tiers } = quota`）的写法。
 */
const RAW_SHAPE =
  /\b(SubscriptionQuota|ClaudeAccountQuota|QuotaTier|CopilotQuota|CopilotQuotaTier|CopilotQuotaSnapshot|CopilotUsageResponse|CodebuddyQuota|WorkBuddyQuota|WorkBuddyQuotaSnapshot|UsageResult|UsageData|UsageTestResult|CodingPlanTestResult|utilization|credentialStatus|credentialMessage|quota_snapshots|premium_interactions|percent_remaining|quota_reset_date|entitlement|has_quota)\b|\.(tiers|expiries)\b|\{[^{}=]*\b(tiers|utilization)\b[^{}=]*\}\s*=/g;

/** 还读原始形状的文件：各自为什么还在、许它出现哪些记号（多了少了都过不了）。 */
const STILL_READS_RAW: Record<string, { why: string; tokens: string[] }> = {
  // —— 用量配置弹窗的「测试」：试跑还没保存的脚本、试查表单里的地址和 Key。结果不属于哪张
  //    卡、不进额度仓库；弹窗把它写成一句摘要（卡片上的额度用的是命令一并给的展示模型） ——
  "components/UsageScriptModal.tsx": {
    why: "试跑 / 试查的结果写成一句摘要",
    tokens: ["UsageData", ".tiers", "utilization"],
  },
  "utils/usageDisplay.ts": {
    why: "同上：脚本结果里的一条怎么写进摘要",
    tokens: ["UsageData"],
  },
  "lib/api/subscription.ts": {
    why: "试查 Coding Plan / 余额两条命令（`get_coding_plan_quota`、`get_balance`）的返回类型",
    tokens: ["SubscriptionQuota", "UsageResult", "UsageTestResult"],
  },
  "lib/api/usage.ts": {
    why: "试跑脚本（`testUsageScript`）的返回类型",
    tokens: ["UsageTestResult"],
  },
  "types.ts": {
    why: "试跑 / 试查拿到的脚本结果的类型",
    tokens: ["UsageData", "UsageResult"],
  },
  "types/subscription.ts": {
    why: "试查 Coding Plan 返回的订阅额度类型",
    tokens: [
      "QuotaTier",
      "SubscriptionQuota",
      "credentialMessage",
      "credentialStatus",
      "utilization",
    ],
  },
  // —— 和额度无关 ——
  "config/codingPlanProviders.ts": {
    why: "注释里提到后端的类型名",
    tokens: ["QuotaTier"],
  },
  "tray-panel/UsageTab.tsx": {
    why: "托盘面板的用量统计，自己的 `UsageData`，不是额度",
    tokens: ["UsageData"],
  },
};

function sourceFiles(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(full, out);
    else if (/\.(ts|tsx)$/.test(entry.name)) out.push(full);
  }
  return out;
}

/** 每个文件里出现的原始形状记号（去重、排好序）。 */
const rawTokens = new Map<string, string[]>();
for (const file of sourceFiles(SRC)) {
  const found = new Set(
    Array.from(fs.readFileSync(file, "utf8").matchAll(RAW_SHAPE), (m) => m[0]),
  );
  if (found.size > 0) {
    rawTokens.set(
      path.relative(SRC, file).split(path.sep).join("/"),
      [...found].sort(),
    );
  }
}
const readsRaw = [...rawTokens.keys()].sort();

describe("raw quota shapes are interpreted by the backend's presentation model", () => {
  it("no file outside the shrinking list reads a raw quota shape", () => {
    expect(readsRaw.filter((name) => !(name in STILL_READS_RAW))).toEqual([]);
  });

  it("the list only names files that still read one, each with a reason", () => {
    expect(
      Object.keys(STILL_READS_RAW).filter((name) => !readsRaw.includes(name)),
    ).toEqual([]);
    for (const [name, { why }] of Object.entries(STILL_READS_RAW)) {
      expect(why.trim(), name).not.toBe("");
    }
  });

  // 名单按「文件 + 许它出现的记号」记：名单里的文件多读了一种原始形状也过不了
  it("a listed file reads exactly the raw tokens it is listed with", () => {
    for (const [name, { tokens }] of Object.entries(STILL_READS_RAW)) {
      expect(rawTokens.get(name) ?? [], name).toEqual([...tokens].sort());
    }
  });

  // 画额度的展示面、查询、事件同步只认展示模型
  it("the presentation path never touches a raw shape", () => {
    for (const name of [
      "components/quota/presentationViews.tsx",
      "components/quota/creditsViews.ts",
      "components/quota/quotaRegistry.tsx",
      "components/quota/quotaRules.ts",
      "components/quota/quotaView.ts",
      "components/quota/subscriptionQuotaLines.ts",
      "components/quota/QuotaFooter.tsx",
      "components/quota/ProviderQuotaFooter.tsx",
      "components/quota/QuotaLines.tsx",
      "components/quota/QuotaBreakdown.tsx",
      "components/CopilotCliQuotaFooter.tsx",
      "components/settings/auth/AccountQuota.tsx",
      "components/settings/auth/RefreshAllQuotaButton.tsx",
      "components/settings/auth/WorkBuddyAccountSection.tsx",
      "components/providers/WorkBuddyOfficialAccountLine.tsx",
      "components/providers/ProviderCard.tsx",
      "hooks/useUsageCacheBridge.ts",
      "lib/query/quotaView.ts",
      "lib/query/queries.ts",
      "lib/query/subscription.ts",
      "lib/query/accountPlans.ts",
      "lib/query/quotaPolicy.ts",
      "lib/api/auth.ts",
      "lib/api/copilot.ts",
      "lib/api/kimiOAuth.ts",
      "App.tsx",
    ]) {
      expect(fs.existsSync(path.join(SRC, name)), name).toBe(true);
      expect(readsRaw, name).not.toContain(name);
    }
    // 吃原始结果的转行函数、按服务各写一份的查询 hook 已经删掉
    for (const name of [
      "components/UsageFooter.tsx",
      "components/quota/quotaViews.tsx",
      "components/quota/copilotQuotaLines.ts",
      "components/providers/workbuddyQuota.ts",
      "lib/query/copilot.ts",
    ]) {
      expect(fs.existsSync(path.join(SRC, name)), name).toBe(false);
    }
  });

  // 「上一次的结果还展不展示」只由后端仓库说（模型里的 stale / shownUntil）：前端不再有
  // 自己的 keep-last-good 窗口和判定
  it("the frontend keeps no keep-last-good logic of its own", () => {
    const offenders = sourceFiles(SRC)
      .filter((file) =>
        /KEEP_LAST_GOOD|resolveDisplayUsage|useKeepLastGood|LastGoodSnapshot/.test(
          fs.readFileSync(file, "utf8"),
        ),
      )
      .map((file) => path.relative(SRC, file).split(path.sep).join("/"));
    expect(offenders).toEqual([]);
  });
});

import fs from "node:fs";
import type { QuotaPresentation, QuotaShape } from "@/lib/api/subscription";
import backend from "../config/backendConstants.json";

/**
 * 原始额度结果 → 后端替它算出的展示模型，按「一模一样的原始结果」到后端生成的夹具
 * （`backendConstants.json` 的 `quotaRawCases`）里查。测试里照旧写服务方 / 后端取数处给的
 * 原始结果（它们描述的是「服务方回了什么」），界面拿到的模型由后端算——夹具里没有这份原始
 * 结果时在这里报错，把它加进 `frontend_parity_tests.rs` 的 `raw_cases` 再重新生成，
 * 不要在测试里手写「原始结果 → 模型」。
 */

type RawShape = QuotaShape;
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Fields = Record<string, unknown>;

const obj = (value: unknown): Fields =>
  value && typeof value === "object" ? (value as Fields) : {};
const or = <T>(value: unknown, fallback: T) => (value ?? fallback) as T;
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);

const expiries = (value: unknown) =>
  value == null
    ? null
    : list(value).map((item) => ({
        credits: obj(item).credits,
        expiresAt: or(obj(item).expiresAt, null),
      }));

const copilotDetail = (value: unknown) => {
  const detail = obj(value);
  // 测试里省掉的项：不限量（付费计划的补全、聊天）
  if (value == null) {
    return { entitlement: 0, remaining: 0, unlimited: true, has_quota: null };
  }
  return {
    entitlement: detail.entitlement,
    remaining: detail.remaining,
    unlimited: or(detail.unlimited, false),
    has_quota: or(detail.has_quota, null),
  };
};

/** 只留决定模型的那些项（查询时间、工具名之类不算），缺省的项补成同一种写法 */
const CANONICAL: Record<RawShape, (raw: Fields) => unknown> = {
  script: (raw) => ({
    success: or(raw.success, false),
    error: or(raw.error, null),
    failureKind: or(raw.failureKind, null),
    data:
      raw.data == null
        ? null
        : list(raw.data).map((item) => {
            const plan = obj(item);
            return {
              planName: or(plan.planName, null),
              extra: or(plan.extra, null),
              isValid: or(plan.isValid, null),
              invalidMessage: or(plan.invalidMessage, null),
              total: or(plan.total, null),
              used: or(plan.used, null),
              remaining: or(plan.remaining, null),
              unit: or(plan.unit, null),
            };
          }),
  }),
  subscription: (raw) => ({
    success: or(raw.success, true),
    credentialStatus: or(raw.credentialStatus, "valid"),
    tiers: list(raw.tiers).map((tier) => ({
      name: obj(tier).name,
      utilization: obj(tier).utilization,
      resetsAt: or(obj(tier).resetsAt, null),
    })),
    extraUsage: or(raw.extraUsage, null),
    resetCredits: or(raw.resetCredits, null),
    creditsBalance: or(raw.creditsBalance, null),
    planName: or(raw.planName, null),
    error: or(raw.error, null),
    failureKind: or(raw.failureKind, null),
  }),
  copilot: (raw) => {
    const usage = raw.usage == null ? null : obj(raw.usage);
    const snapshots = obj(usage?.quota_snapshots);
    return {
      usage: usage && {
        copilot_plan: usage.copilot_plan,
        access_type_sku: or(usage.access_type_sku, null),
        quota_reset_date: usage.quota_reset_date,
        premium: copilotDetail(snapshots.premium_interactions),
        completions: copilotDetail(snapshots.completions),
        chat: copilotDetail(snapshots.chat),
      },
      failureKind: usage ? null : or(raw.failureKind, null),
      error: or(raw.error, null),
    };
  },
  codebuddy: (raw) => ({
    success: or(raw.success, true),
    credentialStatus: or(raw.credentialStatus, "valid"),
    planName: or(raw.planName, null),
    enterprise: or(raw.enterprise, false),
    unlimited: or(raw.unlimited, false),
    total: or(raw.total, 0),
    remaining: or(raw.remaining, 0),
    used: or(raw.used, 0),
    expiries: expiries(raw.expiries),
    error: or(raw.error, null),
    failureKind: or(raw.failureKind, null),
  }),
  workbuddy: (raw) => {
    const snapshot = raw.snapshot == null ? null : obj(raw.snapshot);
    return {
      snapshot: snapshot && {
        planName: or(snapshot.planName, null),
        total: snapshot.total,
        remaining: snapshot.remaining,
        used: snapshot.used,
        unlimited: or(snapshot.unlimited, false),
        expiries: expiries(snapshot.expiries),
      },
      current: or(raw.current, false),
      unavailable: or(raw.unavailable, null),
      error: or(raw.error, null),
    };
  },
};

const canonical = (shape: RawShape, raw: unknown) =>
  JSON.stringify(CANONICAL[shape](obj(raw)));

type RawCase = { raw: Json; view: QuotaPresentation };
const CASES = backend.quotaRawCases as unknown as Record<RawShape, RawCase[]>;

const INDEX = Object.fromEntries(
  (Object.keys(CANONICAL) as RawShape[]).map((shape) => [
    shape,
    new Map(
      CASES[shape].map((entry) => [canonical(shape, entry.raw), entry.view]),
    ),
  ]),
) as Record<RawShape, Map<string, QuotaPresentation>>;

/** 这份原始结果自己记的查询时间（模型里的 `queriedAt` 跟着它） */
function queriedAtOf(shape: RawShape, raw: Fields): number | null | undefined {
  // 脚本结果自己不记查询时间：模型里是后端写进仓库的时刻，测试要别的时刻就自己改
  if (shape === "script") return undefined;
  if (shape === "workbuddy") {
    return raw.snapshot == null
      ? null
      : (obj(raw.snapshot).queriedAt as number | undefined);
  }
  return raw.queriedAt as number | null | undefined;
}

/**
 * 后端替这份原始结果算出的展示模型（一份新的拷贝）。`queriedAt` 跟着测试里给的那份原始
 * 结果，其余都是后端生成的。
 */
export function quotaViewOfRaw(
  shape: RawShape,
  raw: unknown,
): QuotaPresentation {
  const key = canonical(shape, raw);
  const found = INDEX[shape].get(key);
  if (!found) {
    // 生成夹具时照着补：把缺的原始结果攒到一个文件里
    const out = process.env.QUOTA_RAW_CASES_OUT;
    if (out) fs.appendFileSync(out, `${shape}\t${key}\n`);
    throw new Error(
      `No backend-generated quota view for this ${shape} result. Add it to raw_cases() in ` +
        `src-tauri/src/frontend_parity_tests.rs and regenerate backendConstants.json ` +
        `(CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 nextest run --lib frontend_parity):\n${key}`,
    );
  }
  const view = structuredClone(found);
  const queriedAt = queriedAtOf(shape, obj(raw));
  if (queriedAt !== undefined && !(shape === "copilot" && !obj(raw).usage)) {
    // 画着额度的模型没有自己的查询时间时，后端用的是写进仓库的时刻
    view.queriedAt =
      queriedAt ?? (view.status === "lines" ? view.lastSuccessAt : null);
  }
  return view;
}

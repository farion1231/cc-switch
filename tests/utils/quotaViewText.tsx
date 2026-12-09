import { isValidElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { TFunction } from "i18next";
import type { QuotaView } from "@/components/quota/quotaView";

/** 没有值的项不写，数字去掉浮点误差，对象写成 `{键=值, …}` */
function plain(value: unknown): string {
  if (value === null) return "null";
  if (typeof value === "number") {
    return Number.isFinite(value)
      ? String(Math.round(value * 1e9) / 1e9)
      : String(value);
  }
  if (typeof value !== "object") return String(value);
  if (isValidElement(value)) return renderToStaticMarkup(value);
  if (Array.isArray(value)) return `[${value.map(plain).join("; ")}]`;
  const fields = Object.entries(value)
    .filter(([, field]) => field !== undefined)
    .map(([key, field]) => `${key}=${plain(field)}`);
  return `{${fields.join(", ")}}`;
}

/** 文案原样带出键和参数：两条转换写出的句子差一个字都看得出来 */
export const keyedT = ((key: string, params?: Record<string, unknown>) =>
  params ? `${key}${plain(params)}` : key) as unknown as TFunction;

/**
 * 一份要画的额度（`QuotaView`）写成一行文字，快照里一行一个版面；展开时附带的那一块写成它
 * 渲染出来的 HTML。
 */
export function quotaViewText(view: QuotaView): string {
  return plain(view);
}

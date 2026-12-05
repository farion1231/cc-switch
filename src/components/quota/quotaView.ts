import type { ReactNode } from "react";
import type { TFunction } from "i18next";
import type { AppId } from "@/lib/api/types";
import type { QuotaDisplay as QuotaSourceDisplay } from "@/lib/api/subscription";
import type { QuotaBreakdown, QuotaDisplay, QuotaLine } from "./quotaRules";

/** 后端下发的展示种类（`QuotaDisplay.kind`）：登记表按它登记。 */
export type QuotaKind = QuotaSourceDisplay["kind"];

/** 一行额度和它的档名（档名在额度条布局里单独一列）。 */
export interface QuotaRow {
  label: string;
  line: QuotaLine;
  /** 展开时接在这一行后面的一句（脚本附带的说明） */
  note?: string;
}

/** 画在哪：供应商卡片右侧、展开的额度条、授权中心账号行。 */
export type QuotaSurface = "card" | "expanded" | "account";

/** 转行函数拿到的环境：语言、写剩余还是已用、画在哪。 */
export interface QuotaViewContext {
  t: TFunction;
  locale: string;
  display: QuotaDisplay;
  surface: QuotaSurface;
  /** 卡片所在的应用；账号行没有 */
  appId?: AppId;
  /** 行标签写套餐名（授权中心把套餐放在账号第二行，传 false） */
  planInLabel?: boolean;
}

/**
 * 一份额度数据要画的东西，各种数据形状都转成它：成功按行画；查询失败写「额度查询失败」+ 原因；
 * 查成功但没有额度时写一句灰字；null 表示不显示。
 */
export type QuotaView =
  | {
      kind: "rows";
      rows: QuotaRow[];
      /** 卡片上放不下的各档：整列做成一个下拉 */
      breakdown?: QuotaBreakdown;
      /** 展开时的标题，不给写「订阅额度」 */
      title?: string;
      /** 展开时额度条下面附带的一块 */
      footer?: ReactNode;
    }
  | {
      kind: "failed";
      reason: string;
      /** 展开时改写的原因（登录过期时提示怎么重新登录） */
      expandedReason?: string;
      /** 展开时的标题，不给写「订阅额度」 */
      title?: string;
    }
  | { kind: "note"; text: string }
  | null;

/** 各额度查询 hook 归一后的结果：通用的额度区、额度列只认这几项。 */
export interface QuotaQueryState<TData> {
  data: TData | undefined;
  loading: boolean;
  /** 原样传 refetch：额度列靠它返回的结果判断点击重查的成败 */
  refetch: () => unknown;
  /** 只手动查询、还没查过：写「点刷新查询额度」 */
  manualIdle: boolean;
  queriedAt?: number | null;
  /** 请求本身失败、又没有可显示的数据时写的原因 */
  failure?: string;
  /** 上面那种失败在展开时的标题，不给写「订阅额度」 */
  failureTitle?: string;
  /** 没有可画的额度时写的一句（Antigravity 非当前账号从没查到过） */
  emptyNote?: string;
  /** 禁用 ↻ 但保留占位 */
  refreshDisabled?: boolean;
  /** 覆盖 ↻ 的悬停提示 */
  refreshHint?: string;
}

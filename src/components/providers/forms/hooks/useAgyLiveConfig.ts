import { useEffect, useRef, useState } from "react";
import { providersApi } from "@/lib/api";

/** 行里放编辑器投影的键（同后端 `agy_editor::LIVE_CONFIG_KEY`），存行前后端会去掉。 */
export const AGY_LIVE_CONFIG_KEY = "liveConfig";

/** CC Switch 在 config.json 里拥有的顶层键：随卡片切换，由表单上的选项决定。 */
const OWNED_KEYS = ["gateway", "models", "caCertPath"];

function asObject(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** 行（或编辑器投影）里的 config.json，格式化成编辑器文本；没有时为空串。 */
export function agyLiveConfigText(settings: unknown): string {
  const config = asObject(asObject(settings)?.[AGY_LIVE_CONFIG_KEY]);
  return config ? JSON.stringify(config, null, 2) : "";
}

/** 编辑器文本解析成对象；不是 JSON 对象时为 `null`。 */
export function parseAgyLiveConfig(
  text: string,
): Record<string, unknown> | null {
  try {
    return asObject(JSON.parse(text));
  } catch {
    return null;
  }
}

/**
 * 把新投影里 CC Switch 拥有的键换进编辑器文本，其余内容（用户在编辑器里改的全局设置）
 * 保留。键在原文里的位置不变，新出现的排到最后。文本不是 JSON 对象时原样返回。
 */
export function spliceAgyOwnedKeys(
  text: string,
  projected: Record<string, unknown>,
): string {
  const current = parseAgyLiveConfig(text);
  if (!current) return text;
  const next: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(current)) {
    if (!OWNED_KEYS.includes(key)) next[key] = value;
    else if (key in projected) next[key] = projected[key];
  }
  for (const key of OWNED_KEYS) {
    if (key in projected && !(key in next)) next[key] = projected[key];
  }
  return JSON.stringify(next, null, 2);
}

/**
 * Antigravity 编辑器底部的 config.json：初始是打开时的投影；表单上的 Key、地址、协议、
 * 模型、CA 证书一变，就按草稿行重新投影（后端算，和切换同一个补丁），只换回网关那几个键。
 */
export function useAgyLiveConfig({
  enabled,
  initialSettings,
  draftRow,
  category,
}: {
  enabled: boolean;
  initialSettings: unknown;
  /** 表单现在的行（不含 liveConfig）；`null` 表示还拼不出来，不投影 */
  draftRow: Record<string, unknown> | null;
  category?: string;
}) {
  const [text, setText] = useState(() => agyLiveConfigText(initialSettings));
  const draftKey = draftRow ? JSON.stringify(draftRow) : null;
  // 打开时的投影已经对应初始的行，第一次不用再算
  const lastProjected = useRef<string | null>(draftKey);

  useEffect(() => {
    if (!enabled || !draftRow || draftKey === lastProjected.current) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      providersApi
        .getEditorView("agy", draftRow, category)
        .then((view) => {
          if (cancelled) return;
          lastProjected.current = draftKey;
          const projected = asObject(view.settings[AGY_LIVE_CONFIG_KEY]);
          if (!projected) return;
          setText((current) =>
            current.trim()
              ? spliceAgyOwnedKeys(current, projected)
              : JSON.stringify(projected, null, 2),
          );
        })
        .catch((error: unknown) => {
          // 草稿暂时过不了校验（比如选了 OpenAI 协议还没填地址）：保持上一次的显示
          console.warn("[agy] editor projection failed", error);
        });
    }, 300);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
    // draftKey 已经代表 draftRow 的内容，不把对象本身放进依赖
  }, [enabled, draftKey, category]);

  return [text, setText] as const;
}

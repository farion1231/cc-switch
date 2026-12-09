import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query/queries";
import { invalidateProviderCards } from "@/lib/query/quotaSource";
import { invalidateQuotaViews } from "@/lib/query/quotaView";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { Input } from "@/components/ui/input";

/** 输入框里的字 → 存进设置的值：留空是不设（跟随各来源的默认），否则是 1 以上的整数分钟 */
export function parseQuotaIntervalInput(
  text: string,
): { ok: true; minutes: number | undefined } | { ok: false } {
  const trimmed = text.trim();
  if (trimmed === "") return { ok: true, minutes: undefined };
  if (!/^\d+$/.test(trimmed)) return { ok: false };
  const minutes = Number(trimmed);
  return minutes >= 1 && minutes <= 1440
    ? { ok: true, minutes }
    : { ok: false };
}

/**
 * 「额度自动查询间隔」：卡上没单独设间隔的额度多久重查一次（分钟），留空就是各来源自己的
 * 默认。只是把这个数存进设置（和「自动查询额度」同一份）——间隔怎么用由后端一处定
 * （单卡设置优先、同一来源几张卡取最短），界面拿后端随模型下发的间隔排下一次什么时候问。
 * 存完让卡片列表重新解析，新的间隔马上生效，不用重启。
 */
export function QuotaIntervalSetting() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const saved = settings?.quotaAutoQueryMinutes;
  const [text, setText] = useState("");
  const [saving, setSaving] = useState(false);
  const titleId = useId();
  const descriptionId = useId();
  useEffect(() => {
    setText(saved ? String(saved) : "");
  }, [saved]);
  const parsed = parseQuotaIntervalInput(text);

  const commit = async () => {
    if (!parsed.ok) {
      setText(saved ? String(saved) : "");
      return;
    }
    if ((parsed.minutes ?? undefined) === (saved || undefined)) return;
    setSaving(true);
    try {
      const current = await settingsApi.get();
      await settingsApi.save({
        ...current,
        quotaAutoQueryMinutes: parsed.minutes,
      });
    } catch (error) {
      toast.error(t("common.error"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      // 每张卡的间隔是后端解析额度来源时算的：重新解析；缓存着的额度模型里带的还是旧
      // 间隔，也重新问一次（间隔内的只拿回仓库里那份和新间隔，不打上游）
      await invalidateProviderCards(queryClient);
      await invalidateQuotaViews(queryClient);
      setSaving(false);
    }
  };

  return (
    <div className="flex shrink-0 items-center gap-4 rounded-panel border border-border bg-surface py-3 pe-4 ps-4">
      <div className="min-w-0 flex-1 space-y-0.5">
        <p id={titleId} className="m-0 text-body font-medium text-fg-1">
          {t("authCenter.quotaInterval.title", {
            defaultValue: "额度自动查询间隔",
          })}
        </p>
        <p id={descriptionId} className="m-0 text-caption text-fg-2">
          {t("authCenter.quotaInterval.description", {
            defaultValue:
              "卡片上没有单独设置间隔的额度多久自动查询一次。留空则使用各自的默认间隔（一般为 5 分钟）。卡片、授权中心和托盘共用这个间隔，手动刷新不受限制。",
          })}
        </p>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        <Input
          className="w-20 text-end"
          inputMode="numeric"
          value={text}
          disabled={!settings || saving}
          aria-labelledby={titleId}
          aria-describedby={descriptionId}
          aria-invalid={!parsed.ok}
          placeholder={t("authCenter.quotaInterval.placeholder", {
            defaultValue: "默认",
          })}
          onChange={(event) => setText(event.target.value)}
          onBlur={() => void commit()}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
        <span className="text-caption text-fg-2">
          {t("authCenter.quotaInterval.unit", { defaultValue: "分钟" })}
        </span>
      </div>
    </div>
  );
}

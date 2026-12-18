import { useTranslation } from "react-i18next";
import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { ImageDown, Loader2 } from "lucide-react";
import {
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from "@/components/ui/form";
import { Button } from "@/components/ui/button";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { HoverTip } from "@/components/ui/hover-tip";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { IconPicker } from "@/components/IconPicker";
import { getIconMetadata } from "@/icons/extracted/metadata";
import { useWatch, type UseFormReturn } from "react-hook-form";
import type { ProviderFormData } from "@/lib/schemas/provider";
import { providersApi } from "@/lib/api/providers";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { normalizeIconDataUri } from "@/utils/customIcon";
import { NAME_FIELD } from "./helpers/formIssues";
import { FieldError, fieldErrorProps } from "./shared/FieldError";

/**
 * 必填标签：红色「*」画在伪元素里（不进标签文字），输入框另带 aria-required 给读屏。
 */
export const REQUIRED_LABEL =
  "after:ms-0.5 after:text-danger-text after:content-['*']";

interface BasicFormFieldsProps {
  form: UseFormReturn<ProviderFormData>;
  /** Slot to render content between icon and name fields */
  beforeNameSlot?: ReactNode;
  /** 名称框下面的红字 */
  nameError?: string;
}

export function BasicFormFields({
  form,
  beforeNameSlot,
  nameError,
}: BasicFormFieldsProps) {
  const { t } = useTranslation();
  const [iconDialogOpen, setIconDialogOpen] = useState(false);

  // useWatch 只让这里重渲染；form.watch 会让整张表单（ProviderForm）跟着每次按键重渲染
  const [currentIcon, currentIconColor, watchedName, watchedWebsiteUrl] =
    useWatch({
      control: form.control,
      name: ["icon", "iconColor", "name", "websiteUrl"],
    });
  const providerName = watchedName || "Provider";
  const websiteUrl = watchedWebsiteUrl ?? "";
  const trimmedWebsiteUrl = websiteUrl.trim();
  // 从官网取回的图标先放这里预览，用户确认后才写进表单
  const [fetchedIcon, setFetchedIcon] = useState<string | null>(null);
  const [fetchingWebsiteIcon, setFetchingWebsiteIcon] = useState(false);
  // 每次官网地址变化、重新获取或卸载都加一，迟到的结果直接作废
  const fetchSeqRef = useRef(0);
  const effectiveIconColor =
    currentIconColor ||
    (currentIcon ? getIconMetadata(currentIcon)?.defaultColor : undefined);

  useEffect(() => {
    fetchSeqRef.current += 1;
    setFetchedIcon(null);
    setFetchingWebsiteIcon(false);
  }, [websiteUrl]);

  useEffect(
    () => () => {
      fetchSeqRef.current += 1;
    },
    [],
  );

  const handleIconSelect = (icon: string) => {
    const meta = getIconMetadata(icon);
    form.setValue("icon", icon);
    form.setValue("iconColor", meta?.defaultColor ?? "");
    setFetchedIcon(null);
    // 单选：点了就是选好了，不用再找「完成」
    setIconDialogOpen(false);
  };

  const siteIconErrorMessage = (error: unknown) => {
    const message = extractErrorMessage(error);
    if (message.includes("providerIcon.invalidUrl")) {
      return t("providerIcon.invalidUrl", {
        defaultValue: "请输入有效的 https 网站地址",
      });
    }
    if (message.includes("providerIcon.notFound")) {
      return t("providerIcon.notFound", {
        defaultValue: "未找到可用的网站图标",
      });
    }
    return t("providerIcon.fetchFailed", {
      defaultValue: "获取网站图标失败",
    });
  };

  // 只有用户点击按钮才发起网络请求；失败或找不到时保留当前图标，只给出提示
  const handleFetchWebsiteIcon = async () => {
    if (!trimmedWebsiteUrl) return;
    const seq = ++fetchSeqRef.current;
    setFetchingWebsiteIcon(true);
    setFetchedIcon(null);
    try {
      const dataUri = await providersApi.fetchSiteIcon(trimmedWebsiteUrl);
      if (typeof dataUri !== "string" || !dataUri) {
        throw new Error("providerIcon.notFound");
      }
      const normalized = await normalizeIconDataUri(dataUri);
      if (seq !== fetchSeqRef.current) return;
      setFetchedIcon(normalized);
    } catch (error) {
      if (seq !== fetchSeqRef.current) return;
      toast.error(siteIconErrorMessage(error));
    } finally {
      if (seq === fetchSeqRef.current) setFetchingWebsiteIcon(false);
    }
  };

  const handleApplyFetchedIcon = () => {
    if (!fetchedIcon) return;
    form.setValue("icon", fetchedIcon);
    form.setValue("iconColor", "");
    setFetchedIcon(null);
  };

  const iconButton = (
    <>
      <HoverTip
        content={
          currentIcon
            ? t("providerIcon.clickToChange", {
                defaultValue: "点击更换图标",
              })
            : t("providerIcon.clickToSelect", {
                defaultValue: "点击选择图标",
              })
        }
      >
        <button
          type="button"
          onClick={() => setIconDialogOpen(true)}
          aria-label={t("providerIcon.change", { defaultValue: "更换图标" })}
          className="group shrink-0 rounded-[8px]"
        >
          <ProviderIconBox
            icon={currentIcon}
            name={providerName}
            color={effectiveIconColor}
            className="bg-surface transition-colors group-hover:bg-subtle"
          />
        </button>
      </HoverTip>
      <FullScreenPanel
        isOpen={iconDialogOpen}
        title={t("providerIcon.selectIcon", {
          defaultValue: "选择图标",
        })}
        onClose={() => setIconDialogOpen(false)}
      >
        <IconPicker
          value={currentIcon}
          onValueChange={handleIconSelect}
          color={effectiveIconColor}
          defaultName={watchedName ?? ""}
        />
      </FullScreenPanel>
    </>
  );

  return (
    <>
      {/* Slot for additional fields between icon and name */}
      {beforeNameSlot}

      {/* 基础信息 - 网格布局 */}
      <div className="grid grid-cols-2 gap-4">
        <FormField
          control={form.control}
          name="name"
          render={({ field }) => (
            <FormItem>
              <FormLabel className={REQUIRED_LABEL}>
                {t("provider.name")}
              </FormLabel>
              <div className="flex items-center gap-2">
                {iconButton}
                <FormControl>
                  <ImeSafeInput
                    ref={field.ref}
                    name={field.name}
                    value={field.value ?? ""}
                    onValueChange={field.onChange}
                    onBlur={field.onBlur}
                    disabled={field.disabled}
                    placeholder={t("provider.namePlaceholder")}
                    aria-required="true"
                    {...fieldErrorProps(NAME_FIELD, nameError)}
                  />
                </FormControl>
              </div>
              <FieldError field={NAME_FIELD} message={nameError} />
              <FormMessage />
            </FormItem>
          )}
        />

        <FormField
          control={form.control}
          name="notes"
          render={({ field }) => (
            <FormItem>
              <FormLabel>{t("provider.notes")}</FormLabel>
              <FormControl>
                <ImeSafeInput
                  ref={field.ref}
                  name={field.name}
                  value={field.value ?? ""}
                  onValueChange={field.onChange}
                  onBlur={field.onBlur}
                  disabled={field.disabled}
                  placeholder={t("provider.notesPlaceholder")}
                />
              </FormControl>
              <FormMessage />
            </FormItem>
          )}
        />
      </div>

      <FormField
        control={form.control}
        name="websiteUrl"
        render={({ field }) => (
          <FormItem>
            <FormLabel>{t("provider.websiteUrl")}</FormLabel>
            <div className="flex items-center gap-2">
              <div className="min-w-0 flex-1">
                <FormControl>
                  <ImeSafeInput
                    ref={field.ref}
                    name={field.name}
                    value={field.value ?? ""}
                    onValueChange={field.onChange}
                    onBlur={field.onBlur}
                    disabled={field.disabled}
                    placeholder={t("providerForm.websiteUrlPlaceholder")}
                  />
                </FormControl>
              </div>
              <Button
                type="button"
                variant="outline"
                className="shrink-0"
                onClick={() => void handleFetchWebsiteIcon()}
                disabled={!trimmedWebsiteUrl || fetchingWebsiteIcon}
              >
                {fetchingWebsiteIcon ? (
                  <Loader2
                    className="h-4 w-4 animate-spin"
                    aria-hidden="true"
                  />
                ) : (
                  <ImageDown className="h-4 w-4" aria-hidden="true" />
                )}
                {fetchingWebsiteIcon
                  ? t("providerIcon.fetching", {
                      defaultValue: "获取中...",
                    })
                  : t("providerIcon.fetchWebsiteIcon", {
                      defaultValue: "获取网站图标",
                    })}
              </Button>
            </div>
            {fetchedIcon && (
              <div
                className="flex flex-wrap items-center gap-2 rounded-lg border border-border bg-surface p-2"
                role="group"
                aria-label={t("providerIcon.preview", {
                  defaultValue: "预览",
                })}
              >
                <ProviderIconBox
                  icon={fetchedIcon}
                  name={providerName}
                  className="bg-surface"
                />
                <span className="min-w-0 flex-1 text-xs text-fg-2">
                  {t("providerIcon.fetchedPreview", {
                    defaultValue: "网站图标预览",
                  })}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setFetchedIcon(null)}
                >
                  {t("common.cancel", { defaultValue: "取消" })}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  onClick={handleApplyFetchedIcon}
                >
                  {t("providerIcon.applyFetchedIcon", {
                    defaultValue: "使用此图标",
                  })}
                </Button>
              </div>
            )}
            <FormMessage />
          </FormItem>
        )}
      />
    </>
  );
}

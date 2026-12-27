import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import ApiKeyInput from "../ApiKeyInput";
import { settingsApi } from "@/lib/api";
import type { ProviderCategory } from "@/types";

interface ApiKeySectionProps {
  id?: string;
  label?: string;
  value: string;
  onChange: (value: string) => void;
  category?: ProviderCategory;
  shouldShowLink: boolean;
  websiteUrl: string;
  placeholder?: {
    official: string;
    thirdParty: string;
  };
  disabled?: boolean;
  /** 输入框下方的红字 */
  error?: string;
  /** 保存时会校验 Key 非空的表单才传；官方 / 云厂商 / 禁用时不标星 */
  required?: boolean;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  /** 输入框下方的说明；有推广语时让位给推广语 */
  hint?: ReactNode;
}

export function ApiKeySection({
  id,
  label,
  value,
  onChange,
  category,
  shouldShowLink,
  websiteUrl,
  placeholder,
  disabled,
  required = false,
  partnerPromotionKey,
  hint,
  error,
}: ApiKeySectionProps) {
  const { t } = useTranslation();

  const defaultPlaceholder = {
    official: t("providerForm.officialNoApiKey", {
      defaultValue: "官方供应商无需 API Key",
    }),
    thirdParty: t("providerForm.apiKeyAutoFill", {
      defaultValue: "输入 API Key，将自动填充到配置",
    }),
  };

  const finalPlaceholder = placeholder || defaultPlaceholder;
  const isDisabled = disabled ?? category === "official";
  const isRequired =
    required &&
    !isDisabled &&
    category !== "official" &&
    category !== "cloud_provider";

  const showLink = shouldShowLink && Boolean(websiteUrl);
  // 推广语跟着「获取 API Key」走，按输入框说明文字的样式写在框下面（v7 不画推广框）
  const promotion =
    showLink && partnerPromotionKey
      ? t(`providerForm.partnerPromotion.${partnerPromotionKey}`, {
          defaultValue: "",
        })
      : "";

  return (
    <div data-tour="demo-add-apikey">
      <ApiKeyInput
        id={id}
        label={label}
        value={value}
        onChange={onChange}
        placeholder={
          category === "official"
            ? finalPlaceholder.official
            : finalPlaceholder.thirdParty
        }
        disabled={isDisabled}
        required={isRequired}
        labelAside={
          showLink ? (
            <a
              href={websiteUrl}
              rel="noopener noreferrer"
              onClick={(event) => {
                event.preventDefault();
                void settingsApi
                  .openExternal(websiteUrl)
                  .catch(() => undefined);
              }}
              onAuxClick={(event) => event.preventDefault()}
              className="text-caption text-blue-400 dark:text-blue-500 hover:text-blue-500 dark:hover:text-blue-400 transition-colors"
            >
              {t("providerForm.getApiKey", { defaultValue: "获取 API Key" })} ↗
            </a>
          ) : null
        }
        hint={promotion || hint || undefined}
        error={error}
      />
    </div>
  );
}

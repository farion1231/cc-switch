import { useTranslation } from "react-i18next";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { ApiKeySection, FieldError, fieldErrorProps } from "./shared";

export interface DshProfile {
  models?: { id: string }[];
  modelOverrides?: Record<string, unknown>;
  apiKeyEnv?: string;
  baseURL?: string;
}

export function DshCatalogFields({
  providerKey,
  profile,
  apiKey,
  onApiKeyChange,
  modelText,
  onModelsChange,
  error,
}: {
  providerKey: string;
  profile: DshProfile;
  apiKey: string;
  onApiKeyChange: (value: string) => void;
  modelText: string;
  onModelsChange: (value: string) => void;
  error?: string;
}) {
  const { t } = useTranslation();
  return (
    <>
      {profile.baseURL && (
        <p className="break-all font-mono text-sm">{profile.baseURL}</p>
      )}
      {providerKey === "openai-codex" ? (
        <p className="text-sm text-fg-2">{t("dsh.catalog.auth")}</p>
      ) : (
        <ApiKeySection
          id="apiKey"
          value={apiKey}
          onChange={onApiKeyChange}
          placeholder={{
            official: t("apiKeyInput.placeholder"),
            thirdParty: t("apiKeyInput.placeholder"),
          }}
          shouldShowLink={false}
          websiteUrl=""
          hint={
            <>
              {t("dsh.catalog.key")}{" "}
              {profile.apiKeyEnv && <code>{profile.apiKeyEnv}</code>}
            </>
          }
        />
      )}
      {Object.keys(profile.modelOverrides ?? {}).length ? (
        <p className="text-sm text-fg-2">{t("dsh.catalog.overrides")}</p>
      ) : (
        <div className="space-y-2">
          <Label htmlFor="dsh-models">{t("dsh.catalog.models")}</Label>
          <Textarea
            id="dsh-models"
            className="font-mono"
            value={modelText}
            onChange={(event) => onModelsChange(event.target.value)}
            placeholder={t("dsh.catalog.defaults")}
            {...fieldErrorProps("dsh-models", error)}
          />
          <FieldError field="dsh-models" message={error} />
          <p className="text-xs text-fg-2">{t("dsh.catalog.modelHint")}</p>
        </div>
      )}
    </>
  );
}

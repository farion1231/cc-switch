import { useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Label } from "@/components/ui/label";
import { useTranslation } from "react-i18next";
import { ApiKeySection, FieldError, fieldErrorProps } from "./shared";
import { DshModelEditor, type DshModel } from "./DshModelEditor";

export interface DshProfile {
  models?: DshModel[];
  modelOverrides?: Record<string, unknown>;
  apiKeyEnv?: string;
  baseURL?: string;
}

export function DshCatalogFields({
  providerKey,
  profile,
  inherited,
  onBaseURLChange,
  apiKey,
  proxyUrl,
  onApiKeyChange,
  models,
  onModelsChange,
  errorFor,
}: {
  providerKey: string;
  profile: DshProfile;
  inherited: boolean;
  onBaseURLChange: (value: string) => void;
  apiKey: string;
  proxyUrl?: string;
  onApiKeyChange: (value: string) => void;
  models: DshModel[];
  onModelsChange: (value: DshModel[]) => void;
  errorFor: (field: string) => string | undefined;
}) {
  const { t } = useTranslation();
  const [advanced, setAdvanced] = useState(!!profile.baseURL);
  const field = "dsh-base-url";
  const error = errorFor(field);
  const open = advanced || !!error;
  return (
    <>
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
      <section className="space-y-2">
        <Button
          type="button"
          variant="quiet"
          size="sm"
          className="gap-1 px-0"
          aria-expanded={open}
          onClick={() => setAdvanced(!open)}
        >
          {t("omo.advanced")}
          <ChevronRight className={open ? "h-4 w-4 rotate-90" : "h-4 w-4"} />
        </Button>
        {open && (
          <div className="space-y-2 border-l border-border pl-3">
            <Label htmlFor={field}>{t("universalProvider.baseUrl")}</Label>
            <ImeSafeInput
              id={field}
              value={profile.baseURL ?? ""}
              onValueChange={onBaseURLChange}
              placeholder={t("dsh.catalog.urlPlaceholder")}
              autoComplete="off"
              spellCheck={false}
              aria-describedby={field + "-hint"}
              {...fieldErrorProps(field, error)}
            />
            <FieldError field={field} message={error} />
            <p className="text-xs text-fg-2" id={field + "-hint"}>
              {t("dsh.catalog.urlHint")}
            </p>
          </div>
        )}
      </section>
      {Object.keys(profile.modelOverrides ?? {}).length ? (
        <p className="text-sm text-fg-2">{t("dsh.catalog.overrides")}</p>
      ) : (
        <DshModelEditor
          key={providerKey}
          provider={providerKey}
          inherited={inherited}
          proxyUrl={proxyUrl}
          apiKey={profile.baseURL?.trim() ? "" : apiKey}
          models={models}
          onChange={onModelsChange}
          errorFor={errorFor}
        />
      )}
    </>
  );
}

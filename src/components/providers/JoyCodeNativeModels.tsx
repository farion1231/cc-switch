import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useStreamCheck } from "@/hooks/useStreamCheck";
import {
  checkJoyCodeNativeModel,
  type JoyCodeNativeModel,
} from "@/lib/api/joycode";

const protocolNames: Record<JoyCodeNativeModel["protocol"], string> = {
  responses: "OpenAI Responses",
  openai_chat: "OpenAI Chat Completions",
  anthropic: "Anthropic Messages",
};

export function JoyCodeNativeModels({
  models,
}: {
  models: JoyCodeNativeModel[];
}) {
  const { t } = useTranslation();
  const { checkProvider, isChecking } = useStreamCheck(
    "joycode",
    checkJoyCodeNativeModel,
  );
  return (
    <section className="space-y-2">
      <h2 className="text-caption font-semibold text-fg-2">
        {t("joycode.nativeModels", { count: models.length })}
      </h2>
      <ul className="divide-y divide-border rounded-panel border border-border">
        {models.map((item) => (
          <li key={item.id} className="flex items-center gap-3 px-4 py-3">
            <div className="min-w-0 flex-1">
              <div className="break-words text-body font-semibold text-fg-1">
                {item.label}
              </div>
              <div className="break-words text-caption text-fg-2">
                {[
                  item.providerName,
                  item.model !== item.label && item.model,
                  protocolNames[item.protocol],
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            </div>
            <span className="text-caption text-fg-2">
              {t(item.enabled ? "joycode.enabled" : "joycode.disabled")}
            </span>
            <Button
              variant="neutral"
              size="compact"
              disabled={isChecking(item.id)}
              onClick={() => void checkProvider(item.id, item.label)}
            >
              {t("provider.connectivityCheck")}
            </Button>
          </li>
        ))}
      </ul>
    </section>
  );
}

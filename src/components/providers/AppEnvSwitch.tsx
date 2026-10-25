import { useTranslation } from "react-i18next";
import {
  SegmentedControl,
  type SegmentedItem,
} from "@/components/ui/segmented-control";
import type { AppId } from "@/lib/api";
import type { EnvSide } from "@/lib/api/appEnv";
import { useAppEnvsQuery, useSwitchAppEnvMutation } from "@/lib/query/appEnv";

type Side = "active" | "other";

/**
 * 供应商页右上角的运行环境切换（Windows / WSL）。只在这个应用接入了另一个环境时出现；
 * 切换后整页显示那个环境的供应商状态，切换本身不写配置文件。
 */
export function AppEnvSwitch({ app }: { app: AppId }) {
  const { t } = useTranslation();
  const { data } = useAppEnvsQuery();
  const switchEnv = useSwitchAppEnvMutation();
  const view = data?.apps.find((entry) => entry.app === app);
  if (!view?.other) return null;

  const label = (side: EnvSide) =>
    side.kind === "wsl" ? t("appEnv.wsl") : t("appEnv.windows");
  const sides: Array<[Side, EnvSide]> = [
    ["active", view.active],
    ["other", view.other],
  ];
  // Windows 固定在左边，不随接着哪个而换位置。
  sides.sort(
    ([, a], [, b]) => Number(a.kind === "wsl") - Number(b.kind === "wsl"),
  );
  const items: SegmentedItem<Side>[] = sides.map(([value, side]) => ({
    value,
    label: label(side),
    disabled: switchEnv.isPending,
  }));

  return (
    <SegmentedControl
      size="sm"
      aria-label={t("appEnv.switchLabel")}
      items={items}
      value="active"
      onValueChange={(value) => {
        if (value === "other" && !switchEnv.isPending) {
          switchEnv.mutate(app);
        }
      }}
    />
  );
}

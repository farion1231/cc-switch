import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import type {
  AccountFailover,
  AccountRoutePolicy,
  AccountStrategy,
  AffinityMode,
  ModelFailover,
  ModelRoutePolicy,
  ModelStrategy,
  SmartWeights,
} from "@/types/gateway";

const MODEL_STRATEGIES: ModelStrategy[] = [
  "smart",
  "order",
  "weight",
  "least_used",
  "earliest_reset",
  "round_robin",
  "manual",
];

const ACCOUNT_STRATEGIES: AccountStrategy[] = [
  "smart",
  "order",
  "weight",
  "least_used",
  "earliest_reset",
  "round_robin",
  "drain",
  "manual",
];

const AFFINITIES: AffinityMode[] = ["off", "session", "session_strict"];
const MODEL_FAILOVERS: ModelFailover[] = ["next_member", "stop"];
const ACCOUNT_FAILOVERS: AccountFailover[] = [
  "next_account",
  "next_member",
  "stop",
];

const SMART_METRICS: Array<keyof SmartWeights> = [
  "quota",
  "reset",
  "weight",
  "latency",
  "failure",
  "cost",
];

interface Props {
  kind: "model" | "account";
  value: ModelRoutePolicy | AccountRoutePolicy;
  onChange: (value: ModelRoutePolicy | AccountRoutePolicy) => void;
  idPrefix: string;
  compact?: boolean;
}

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <label className="space-y-1 text-caption text-fg-2">
      <span className="block font-medium">{label}</span>
      {children}
      {hint && <span className="block text-fg-3">{hint}</span>}
    </label>
  );
}

function NumberInput({
  value,
  onChange,
  min = 0,
  max,
  step = 1,
  suffix,
  label,
  hint,
}: {
  value: number;
  onChange: (value: number) => void;
  min?: number;
  max?: number;
  step?: number;
  suffix?: string;
  label: string;
  hint?: string;
}) {
  return (
    <Field label={label} hint={hint}>
      <span className="flex items-center gap-1.5">
        <Input
          type="number"
          className="h-control-sm text-caption"
          value={Number.isFinite(value) ? value : 0}
          min={min}
          max={max}
          step={step}
          onChange={(event) => {
            const next = Number(event.target.value);
            if (Number.isFinite(next)) onChange(next);
          }}
        />
        {suffix && (
          <span className="shrink-0 text-caption text-fg-3">{suffix}</span>
        )}
      </span>
    </Field>
  );
}

function Section({
  title,
  hint,
  children,
}: {
  title: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <section className="space-y-2.5 rounded-card border border-border bg-subtle/30 p-3">
      <div>
        <h3 className="text-caption font-semibold text-fg-1">{title}</h3>
        {hint && <p className="mt-0.5 text-caption text-fg-3">{hint}</p>}
      </div>
      {children}
    </section>
  );
}

/**
 * 结构化路由策略表单。
 *
 * 所有字段都来自现有路由契约；选择“智能”时才展开六项评分权重。账号层
 * 额外显示熔断、并发、限速、排队和额度保护，不使用 JSON 文本编辑。
 */
export function GatewayPolicyForm({
  kind,
  value,
  onChange,
  idPrefix,
  compact = false,
}: Props) {
  const { t } = useTranslation();
  const model = value as ModelRoutePolicy;
  const account = value as AccountRoutePolicy;
  const strategies = kind === "account" ? ACCOUNT_STRATEGIES : MODEL_STRATEGIES;
  const failovers = kind === "account" ? ACCOUNT_FAILOVERS : MODEL_FAILOVERS;
  const updateAny = (patch: Partial<ModelRoutePolicy>) => {
    if (kind === "account") {
      onChange({ ...account, ...patch } as AccountRoutePolicy);
    } else {
      onChange({ ...model, ...patch } as ModelRoutePolicy);
    }
  };
  const updateAccount = (patch: Partial<AccountRoutePolicy>) => {
    onChange({ ...account, ...patch });
  };
  const updateSmartWeights = (patch: Partial<SmartWeights>) => {
    updateAny({ smartWeights: { ...model.smartWeights, ...patch } });
  };
  const controls = compact ? "md:grid-cols-3" : "md:grid-cols-2 xl:grid-cols-3";
  const strategy = kind === "account" ? account.strategy : model.strategy;
  const smartTotal = SMART_METRICS.reduce(
    (sum, key) => sum + Math.max(0, Number(model.smartWeights[key]) || 0),
    0,
  );
  const strategyLabel = (id: string) =>
    t(`gateway.policyLabel.strategy.${id}`, { defaultValue: id }) as string;
  const failoverLabel = (id: string) =>
    t(`gateway.policyLabel.failover.${id}`, { defaultValue: id }) as string;
  const affinityLabel = (id: string) =>
    t(`gateway.policyLabel.affinity.${id}`, { defaultValue: id }) as string;
  const metricLabel = (id: string) =>
    t(`gateway.policyLabel.metric.${id}`, { defaultValue: id }) as string;

  return (
    <div className="space-y-3" data-policy-kind={kind}>
      <div className={`grid gap-3 ${controls}`}>
        <Field
          label={t("gateway.routingStrategy", { defaultValue: "选择策略" })}
          hint={t("gateway.strategyHint", {
            defaultValue: "按这里的依据给候选排序；智能模式使用下方六项评分。",
          })}
        >
          <select
            id={`${idPrefix}-strategy`}
            className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2.5 text-caption text-fg-1"
            value={strategy}
            onChange={(event) =>
              updateAny({
                strategy: event.target.value as ModelStrategy & AccountStrategy,
              } as Partial<ModelRoutePolicy>)
            }
          >
            {strategies.map((item) => (
              <option key={item} value={item}>
                {strategyLabel(item)}
              </option>
            ))}
          </select>
        </Field>

        <Field
          label={t("gateway.affinity", { defaultValue: "会话亲和" })}
          hint={t("gateway.affinityHint", {
            defaultValue: "同一会话优先留在上次选中的目标。",
          })}
        >
          <select
            id={`${idPrefix}-affinity`}
            className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2.5 text-caption text-fg-1"
            value={model.affinity}
            onChange={(event) =>
              updateAny({ affinity: event.target.value as AffinityMode })
            }
          >
            {AFFINITIES.map((item) => (
              <option key={item} value={item}>
                {affinityLabel(item)}
              </option>
            ))}
          </select>
        </Field>

        <Field
          label={t("gateway.failover", { defaultValue: "失败后" })}
          hint={t("gateway.failoverHint", {
            defaultValue: "当前目标不可用时继续尝试，或立即返回错误。",
          })}
        >
          <select
            id={`${idPrefix}-failover`}
            className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2.5 text-caption text-fg-1"
            value={model.failover}
            onChange={(event) =>
              updateAny({ failover: event.target.value as ModelFailover })
            }
          >
            {failovers.map((item) => (
              <option key={item} value={item}>
                {failoverLabel(item)}
              </option>
            ))}
          </select>
        </Field>
      </div>

      {strategy === "smart" && (
        <Section
          title={t("gateway.smartWeights", { defaultValue: "智能评分权重" })}
          hint={t("gateway.smartWeightsHint", {
            defaultValue:
              "权重按百分比设置，不必合计为 100%；当前合计 {{total}}%。",
            total: Math.round(smartTotal * 100),
          })}
        >
          <div className="grid gap-2.5 sm:grid-cols-2 xl:grid-cols-3">
            {SMART_METRICS.map((metric) => (
              <NumberInput
                key={metric}
                label={metricLabel(metric)}
                value={Math.round(model.smartWeights[metric] * 100)}
                min={0}
                max={100}
                suffix="%"
                onChange={(next) =>
                  updateSmartWeights({ [metric]: next / 100 })
                }
              />
            ))}
          </div>
        </Section>
      )}

      <Section
        title={t("gateway.retryAndTimeouts", {
          defaultValue: "重试、冷却与超时",
        })}
      >
        <div className={`grid gap-3 ${controls}`}>
          <NumberInput
            label={t("gateway.maxAttempts", { defaultValue: "最多尝试" })}
            hint={t("gateway.maxAttemptsHint", {
              defaultValue: "包含第一次，取值 1–20。",
            })}
            value={model.maxAttempts}
            min={1}
            max={20}
            suffix={t("gateway.times", { defaultValue: "次" })}
            onChange={(next) => updateAny({ maxAttempts: Math.round(next) })}
          />
          <NumberInput
            label={t("gateway.cooldownSeconds", { defaultValue: "失败冷却" })}
            value={model.cooldownSeconds}
            min={0}
            suffix={t("gateway.seconds", { defaultValue: "秒" })}
            onChange={(next) =>
              updateAny({ cooldownSeconds: Math.max(0, Math.round(next)) })
            }
          />
          {model.affinity !== "off" && (
            <NumberInput
              label={t("gateway.affinityTtl", { defaultValue: "亲和有效期" })}
              value={model.affinityTtlSeconds}
              min={1}
              suffix={t("gateway.seconds", { defaultValue: "秒" })}
              onChange={(next) =>
                updateAny({
                  affinityTtlSeconds: Math.max(1, Math.round(next)),
                })
              }
            />
          )}
          <NumberInput
            label={t("gateway.firstTokenTimeout", {
              defaultValue: "首字超时",
            })}
            value={model.firstTokenTimeoutMs / 1000}
            min={0.001}
            step={0.5}
            suffix={t("gateway.seconds", { defaultValue: "秒" })}
            onChange={(next) =>
              updateAny({
                firstTokenTimeoutMs: Math.max(1, Math.round(next * 1000)),
              })
            }
          />
          <NumberInput
            label={t("gateway.idleTimeout", { defaultValue: "空流转超时" })}
            value={model.idleTimeoutMs / 1000}
            min={0.001}
            step={0.5}
            suffix={t("gateway.seconds", { defaultValue: "秒" })}
            onChange={(next) =>
              updateAny({
                idleTimeoutMs: Math.max(1, Math.round(next * 1000)),
              })
            }
          />
          <NumberInput
            label={t("gateway.totalTimeout", { defaultValue: "总超时" })}
            value={model.totalTimeoutMs / 1000}
            min={0.001}
            step={1}
            suffix={t("gateway.seconds", { defaultValue: "秒" })}
            onChange={(next) =>
              updateAny({
                totalTimeoutMs: Math.max(1, Math.round(next * 1000)),
              })
            }
          />
        </div>
        <p className="text-caption text-fg-3">
          {t("gateway.timeoutOrderHint", {
            defaultValue: "必须满足：首字超时 ≤ 空流转超时 ≤ 总超时。",
          })}
        </p>
      </Section>

      {kind === "account" && (
        <>
          <Section
            title={t("gateway.circuitBreaker", {
              defaultValue: "账号熔断",
            })}
          >
            <div className={`grid gap-3 ${controls}`}>
              <NumberInput
                label={t("gateway.circuitFailureThreshold", {
                  defaultValue: "连续失败阈值",
                })}
                value={account.circuitFailureThreshold}
                min={1}
                suffix={t("gateway.times", { defaultValue: "次" })}
                onChange={(next) =>
                  updateAccount({
                    circuitFailureThreshold: Math.max(1, Math.round(next)),
                  })
                }
              />
              <NumberInput
                label={t("gateway.circuitSuccessThreshold", {
                  defaultValue: "恢复成功阈值",
                })}
                value={account.circuitSuccessThreshold}
                min={1}
                suffix={t("gateway.times", { defaultValue: "次" })}
                onChange={(next) =>
                  updateAccount({
                    circuitSuccessThreshold: Math.max(1, Math.round(next)),
                  })
                }
              />
              <NumberInput
                label={t("gateway.circuitTimeout", {
                  defaultValue: "熔断保持",
                })}
                value={account.circuitTimeoutSeconds}
                min={1}
                suffix={t("gateway.seconds", { defaultValue: "秒" })}
                onChange={(next) =>
                  updateAccount({
                    circuitTimeoutSeconds: Math.max(1, Math.round(next)),
                  })
                }
              />
              <NumberInput
                label={t("gateway.circuitErrorRate", {
                  defaultValue: "错误率阈值",
                })}
                value={Math.round(account.circuitErrorRateThreshold * 100)}
                min={0}
                max={100}
                suffix="%"
                onChange={(next) =>
                  updateAccount({
                    circuitErrorRateThreshold: Math.min(
                      1,
                      Math.max(0, next / 100),
                    ),
                  })
                }
              />
              <NumberInput
                label={t("gateway.circuitMinRequests", {
                  defaultValue: "最少样本数",
                })}
                value={account.circuitMinRequests}
                min={0}
                suffix={t("gateway.times", { defaultValue: "次" })}
                onChange={(next) =>
                  updateAccount({
                    circuitMinRequests: Math.max(0, Math.round(next)),
                  })
                }
              />
            </div>
          </Section>

          <Section
            title={t("gateway.accountCapacity", {
              defaultValue: "并发、限速与额度",
            })}
          >
            <div className={`grid gap-3 ${controls}`}>
              <NumberInput
                label={t("gateway.maxConcurrency", {
                  defaultValue: "最大并发",
                })}
                hint={t("gateway.zeroUnlimited", {
                  defaultValue: "0 表示不限制。",
                })}
                value={account.maxConcurrency}
                min={0}
                onChange={(next) =>
                  updateAccount({
                    maxConcurrency: Math.max(0, Math.round(next)),
                  })
                }
              />
              <NumberInput
                label={t("gateway.rpmLimit", { defaultValue: "每分钟请求" })}
                hint={t("gateway.zeroUnlimited", {
                  defaultValue: "0 表示不限制。",
                })}
                value={account.rpmLimit}
                min={0}
                onChange={(next) =>
                  updateAccount({ rpmLimit: Math.max(0, Math.round(next)) })
                }
              />
              <NumberInput
                label={t("gateway.queueLimit", { defaultValue: "排队上限" })}
                value={account.queueLimit}
                min={0}
                onChange={(next) =>
                  updateAccount({ queueLimit: Math.max(0, Math.round(next)) })
                }
              />
              <NumberInput
                label={t("gateway.queueWait", { defaultValue: "最长排队" })}
                value={account.queueWaitMs}
                min={0}
                suffix={t("gateway.milliseconds", { defaultValue: "毫秒" })}
                onChange={(next) =>
                  updateAccount({ queueWaitMs: Math.max(0, Math.round(next)) })
                }
              />
              <NumberInput
                label={t("gateway.quotaGuard", {
                  defaultValue: "额度保护下限",
                })}
                hint={t("gateway.quotaGuardHint", {
                  defaultValue: "剩余额度低于该百分比时不再优先选择。",
                })}
                value={account.quotaGuardPercent}
                min={0}
                max={100}
                suffix="%"
                onChange={(next) =>
                  updateAccount({
                    quotaGuardPercent: Math.min(100, Math.max(0, next)),
                  })
                }
              />
              <NumberInput
                label={t("gateway.usageWindow", {
                  defaultValue: "用量窗口",
                })}
                value={account.usageWindowSeconds}
                min={1}
                suffix={t("gateway.seconds", { defaultValue: "秒" })}
                onChange={(next) =>
                  updateAccount({
                    usageWindowSeconds: Math.max(1, Math.round(next)),
                  })
                }
              />
            </div>
            <label className="flex items-center justify-between gap-4 rounded-control border border-border bg-surface px-3 py-2">
              <span>
                <span className="block text-caption font-medium text-fg-1">
                  {t("gateway.drainExistingConcurrency", {
                    defaultValue: "排空时等待现有请求结束",
                  })}
                </span>
                <span className="block text-caption text-fg-3">
                  {t("gateway.drainExistingConcurrencyHint", {
                    defaultValue:
                      "账号转入排空后不再接收新请求，现有请求仍各自结束。",
                  })}
                </span>
              </span>
              <Switch
                checked={account.drainExistingConcurrency}
                onCheckedChange={(checked) =>
                  updateAccount({ drainExistingConcurrency: checked })
                }
                aria-label={t("gateway.drainExistingConcurrency", {
                  defaultValue: "排空时等待现有请求结束",
                })}
              />
            </label>
          </Section>
        </>
      )}
    </div>
  );
}

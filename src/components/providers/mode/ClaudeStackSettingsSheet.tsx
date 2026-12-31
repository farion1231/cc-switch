import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { HelpTip } from "@/components/ui/help-tip";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { useProxyStack, useSetProxyStackRoleBindings } from "@/lib/query/proxy";
import {
  STACK_ROLES,
  type StackRole,
  type StackRoleBinding,
  type StackRoleBindings,
  type StackRoleCandidate,
} from "@/types/proxy";

/** Select 里「跟随默认」那项的值；档位绑定用 U+001F 分隔 providerId 和 modelId */
const DEFAULT_VALUE = "__follow_default__";
const SEP = "\u001f";

/** 一档的选择：`null` 表示跟随当前默认供应商 */
type RolePick = StackRoleBinding | null;
type RoleDraft = Record<StackRole, RolePick>;

const emptyDraft = (): RoleDraft => ({
  haiku: null,
  sonnet: null,
  opus: null,
  fable: null,
});

const encodePick = (pick: RolePick): string =>
  pick ? `${pick.providerId}${SEP}${pick.modelId}` : DEFAULT_VALUE;

const samePick = (a: RolePick, b: RolePick): boolean =>
  (a === null && b === null) ||
  (a !== null &&
    b !== null &&
    a.providerId === b.providerId &&
    a.modelId === b.modelId);

const roleLabel = (role: StackRole): string =>
  role.charAt(0).toUpperCase() + role.slice(1);

interface ClaudeStackSettingsSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * Claude Code 聚合页签上的「聚合设置」：四个档位分别用哪个模型，一次提交保存。没绑定的
 * 档位直接显示它实际会用的模型（默认供应商的），不让用户自己去推。保存的绑定失效时保留原值
 * 并提示，不悄悄改掉。
 */
export function ClaudeStackSettingsSheet({
  open,
  onOpenChange,
}: ClaudeStackSettingsSheetProps) {
  const { t } = useTranslation();
  const { data: stack, isPending: loading } = useProxyStack("claude", open);
  const setRoleBindings = useSetProxyStackRoleBindings();

  const candidates = useMemo(
    () => stack?.roleCandidates ?? [],
    [stack?.roleCandidates],
  );
  // 后端按供应商连续排列；同一家的归成一组
  const groups = useMemo(() => {
    const byProvider = new Map<string, StackRoleCandidate[]>();
    for (const item of candidates) {
      const group = byProvider.get(item.providerId);
      if (group) group.push(item);
      else byProvider.set(item.providerId, [item]);
    }
    return [...byProvider.entries()];
  }, [candidates]);
  const invalidRoles = useMemo(
    () => new Set(stack?.roleInvalid ?? []),
    [stack?.roleInvalid],
  );
  const candidateKeys = useMemo(
    () => new Set(candidates.map((item) => encodePick(item))),
    [candidates],
  );

  // 打开后按后端返回的绑定起稿；中途查询刷新不覆盖正在编辑的草稿，关掉再开重新起稿
  const [draft, setDraft] = useState<RoleDraft | null>(null);
  useEffect(() => {
    if (!open) {
      setDraft(null);
      return;
    }
    if (draft === null && stack) {
      const next = emptyDraft();
      for (const role of STACK_ROLES) {
        next[role] = stack.roleBindings?.[role] ?? null;
      }
      setDraft(next);
    }
  }, [open, stack, draft]);

  const dirty = useMemo(() => {
    if (!draft) return false;
    return STACK_ROLES.some(
      (role) => !samePick(draft[role], stack?.roleBindings?.[role] ?? null),
    );
  }, [draft, stack?.roleBindings]);

  const pickFor = (role: StackRole, value: string) => {
    if (value !== DEFAULT_VALUE && !candidateKeys.has(value)) return;
    setDraft((current) => {
      if (!current) return current;
      const next = { ...current };
      if (value === DEFAULT_VALUE) {
        next[role] = null;
      } else {
        const [providerId, modelId] = value.split(SEP);
        next[role] = { providerId, modelId };
      }
      return next;
    });
  };

  const save = () => {
    if (!draft || !stack) return;
    const bindings: StackRoleBindings = {};
    for (const role of STACK_ROLES) {
      const pick = draft[role];
      if (pick) bindings[role] = pick;
    }
    setRoleBindings.mutate(
      { appType: "claude", bindings },
      { onSuccess: () => onOpenChange(false) },
    );
  };

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent width={420} closeLabel={t("common.close")}>
        <SheetHeader>
          <SheetTitle>{t("mode.stackSettings.title")}</SheetTitle>
          <SheetDescription>{APP_DISPLAY_NAME.claude}</SheetDescription>
        </SheetHeader>
        <SheetBody>
          <div className="flex flex-col gap-4">
            <div className="flex items-center gap-1">
              <h3 className="text-body font-semibold text-fg-1">
                {t("mode.roleBindingsTitle")}
              </h3>
              <HelpTip title={t("mode.roleBindingsTitle")}>
                {t("mode.roleBindingsLead")}
              </HelpTip>
            </div>
            {!stack && !loading && (
              <p className="text-caption text-warning-text">
                {t("mode.roleBindingsUnavailable")}
              </p>
            )}
            {STACK_ROLES.map((role) => {
              const current = draft?.[role] ?? null;
              const selected =
                current &&
                candidates.find((candidate) => samePick(candidate, current));
              const inCandidates = !!selected;
              const defaultModel = stack?.roleDefaults?.[role];
              const defaultLabel = defaultModel
                ? t("mode.roleBindingDefaultModel", { model: defaultModel })
                : t("mode.roleBindingDefault");
              const invalidLabel =
                current &&
                `${current.modelId} · ${t("mode.roleBindingInvalidTag")}`;
              const invalid =
                (invalidRoles.has(role) &&
                  samePick(current, stack?.roleBindings?.[role] ?? null)) ||
                (current !== null && !inCandidates);
              return (
                <div
                  key={role}
                  className="grid grid-cols-[64px_minmax(0,1fr)] items-center gap-x-2 gap-y-1.5"
                >
                  <span className="text-sm font-medium text-fg-1">
                    {roleLabel(role)}
                  </span>
                  <Select
                    value={encodePick(current)}
                    onValueChange={(value) => pickFor(role, value)}
                    disabled={!draft || setRoleBindings.isPending}
                  >
                    <SelectTrigger aria-label={roleLabel(role)}>
                      <SelectValue>
                        {current
                          ? (selected?.displayName ?? invalidLabel)
                          : defaultLabel}
                      </SelectValue>
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={DEFAULT_VALUE}>
                        {defaultLabel}
                      </SelectItem>
                      {groups.map(([providerId, models]) => (
                        <SelectGroup key={providerId}>
                          <SelectLabel className="text-caption font-medium text-fg-2">
                            {models[0].providerName}
                          </SelectLabel>
                          {models.map((candidate) => (
                            <SelectItem
                              key={candidate.modelId}
                              value={encodePick(candidate)}
                            >
                              {candidate.name}
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      ))}
                      {current !== null && !inCandidates && (
                        <SelectItem value={encodePick(current)}>
                          {invalidLabel}
                        </SelectItem>
                      )}
                    </SelectContent>
                  </Select>
                  {invalid && (
                    <p className="col-start-2 text-caption text-warning-text">
                      {t("mode.roleBindingInvalid")}
                    </p>
                  )}
                </div>
              );
            })}
          </div>
        </SheetBody>
        <SheetFooter className="justify-between">
          <Button
            variant="ghost"
            size="compact"
            disabled={
              !draft ||
              STACK_ROLES.every((role) => draft[role] === null) ||
              setRoleBindings.isPending
            }
            onClick={() => setDraft(emptyDraft())}
          >
            {t("mode.roleBindingsReset")}
          </Button>
          <Button
            variant="solid"
            size="compact"
            disabled={!stack || !dirty || setRoleBindings.isPending}
            onClick={save}
          >
            {setRoleBindings.isPending ? t("common.saving") : t("common.save")}
          </Button>
        </SheetFooter>
      </SheetContent>
    </Sheet>
  );
}

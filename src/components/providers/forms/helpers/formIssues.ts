import type { TFunction } from "i18next";

/** 保存前必须解决的一处问题。 */
export interface FormIssue {
  /** 出错输入框的元素 id；供应商名称用 `NAME_FIELD` */
  field: string;
  message: string;
  /** 输入时就显示（重复、格式不合规），不等点保存；没填的等点了保存再提示 */
  live?: boolean;
  /** 字段收在折叠区里时先展开 */
  reveal?: () => void;
}

export const NAME_FIELD = "name";

export const isHttpUrl = (value: string) => {
  try {
    const url = new URL(value.trim());
    return (
      (url.protocol === "http:" || url.protocol === "https:") &&
      Boolean(url.host)
    );
  } catch {
    return false;
  }
};

/** WorkBuddy、CodeBuddy 启动时会展开 `${VAR}`，带变量的地址没法在这里校验。 */
export const isHttpUrlOrTemplate = (value: string) =>
  value.includes("${") || isHttpUrl(value);

export const nameIssues = (t: TFunction, name: string): FormIssue[] =>
  name.trim()
    ? []
    : [{ field: NAME_FIELD, message: t("providerForm.fillSupplierName") }];

export function providerKeyIssues(
  t: TFunction,
  field: string,
  {
    value,
    valid,
    duplicate,
    invalidMessage = t("opencode.providerKeyInvalid"),
  }: {
    value: string;
    valid: boolean;
    duplicate: boolean;
    invalidMessage?: string;
  },
): FormIssue[] {
  if (!value) return [{ field, message: t("opencode.providerKeyRequired") }];
  if (duplicate)
    return [{ field, message: t("opencode.providerKeyDuplicate"), live: true }];
  return valid ? [] : [{ field, message: invalidMessage, live: true }];
}

export const apiKeyIssues = (
  t: TFunction,
  field: string,
  filled: boolean,
): FormIssue[] =>
  filled
    ? []
    : [{ field, message: t("providerForm.validation.apiKeyRequired") }];

export function urlIssues(
  t: TFunction,
  field: string,
  value: string,
  isValid: (value: string) => boolean = isHttpUrl,
): FormIssue[] {
  if (!value.trim())
    return [{ field, message: t("providerForm.validation.urlRequired") }];
  return isValid(value)
    ? []
    : [
        {
          field,
          message: t("providerForm.validation.urlInvalid"),
          live: true,
        },
      ];
}

/**
 * 模型列表：至少一行（没有时指到「添加模型」按钮），每行都要有 ID。
 * 同一个 ID 写了两次时标后面那行；允许重复的应用（Kimi）传 `allowDuplicates`。
 */
export function modelIssues(
  t: TFunction,
  addButton: string,
  rows: readonly { field: string; id: string }[],
  { allowDuplicates = false }: { allowDuplicates?: boolean } = {},
): FormIssue[] {
  if (rows.length === 0)
    return [{ field: addButton, message: t("opencode.modelsRequired") }];
  const seen = new Set<string>();
  return rows.flatMap(({ field, id }): FormIssue[] => {
    const model = id.trim();
    if (!model)
      return [{ field, message: t("providerForm.validation.modelIdRequired") }];
    if (!allowDuplicates && seen.has(model))
      return [
        {
          field,
          message: t("providerForm.validation.modelIdDuplicate", { model }),
          live: true,
        },
      ];
    seen.add(model);
    return [];
  });
}

import { useState } from "react";
import { NAME_FIELD, type FormIssue } from "../helpers/formIssues";

/** 名称框的 id 由 FormControl 生成，按 name 属性找；编辑器的 id 在外层 div 上，往里找能聚焦的。 */
function focusField(field: string) {
  const element =
    field === NAME_FIELD
      ? document.querySelector<HTMLElement>(
          `#provider-form [name="${NAME_FIELD}"]`,
        )
      : document.getElementById(field);
  const focusable = "input, textarea, button, [contenteditable='true']";
  const target = element?.matches(focusable)
    ? element
    : element?.querySelector<HTMLElement>(focusable);
  target?.focus();
}

/**
 * 供应商表单的保存校验：保存按钮一直能点，点了有问题就标红并跳到第一处。
 * 表单每次渲染按页面从上到下的顺序给出当前全部问题。
 *
 * @param scope 换了就当作新表单（传选中的预设 id），之前点保存留下的红字不带过去
 */
export function useFormIssues(issues: readonly FormIssue[], scope: string) {
  const [attemptedScope, setAttemptedScope] = useState<string | null>(null);
  const attempted = attemptedScope === scope;

  return {
    /** 这个字段现在该显示的红字 */
    errorFor: (field: string) =>
      issues.find((issue) => issue.field === field && (attempted || issue.live))
        ?.message,
    /** 点保存时调用：有问题返回 true，并展开、聚焦第一处 */
    blockSave: () => {
      const first = issues[0];
      if (!first) return false;
      setAttemptedScope(scope);
      first.reveal?.();
      // 等红字和展开的行渲染出来再聚焦
      requestAnimationFrame(() => focusField(first.field));
      return true;
    },
  };
}

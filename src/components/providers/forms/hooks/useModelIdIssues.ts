import { useCallback, useState } from "react";
import type { FormIssue } from "../helpers/formIssues";

/** 收集 `ModelIdInput` 里还没法提交的 ID：它们不在模型列表里，表单自己看不到。 */
export function useModelIdIssues() {
  const [modelIdIssues, setIssues] = useState<FormIssue[]>([]);
  const onModelIdIssue = useCallback(
    (field: string, issue: FormIssue | null) =>
      setIssues((prev) => {
        const rest = prev.filter((item) => item.field !== field);
        return issue ? [...rest, issue] : rest;
      }),
    [],
  );
  return { modelIdIssues, onModelIdIssue };
}

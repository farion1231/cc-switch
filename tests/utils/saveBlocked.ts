import { fireEvent, waitFor } from "@testing-library/react";
import { expect, type Mock } from "vitest";

/**
 * 点保存应当被拦下：没有提交，光标落在出错的字段上，字段下面有红字。
 *
 * @param field 出错字段的元素 id；供应商名称写 "name"
 * @param message 期望的红字；配置编辑框自己显示错误的，不传
 */
export async function expectSaveBlocked(
  save: HTMLElement,
  submit: Mock,
  field: string,
  message?: string,
) {
  const calls = submit.mock.calls.length;
  expect(save).toBeEnabled();
  fireEvent.click(save);
  await waitFor(() => {
    const target =
      field === "name"
        ? document.querySelector('[name="name"]')
        : document.getElementById(field);
    expect(target).not.toBeNull();
    expect(target).toHaveFocus();
  });
  if (message)
    expect(document.getElementById(`${field}-error`)).toHaveTextContent(
      message,
    );
  expect(submit).toHaveBeenCalledTimes(calls);
}

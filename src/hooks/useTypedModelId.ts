import { useRef, type FocusEvent } from "react";

/**
 * 手打模型 ID 的输入框：离开时 ID 和进来时不同才调 `onTyped`，用来补参数。只是路过不调，
 * 否则用户特意清空的参数会被填回来。同一时间只有一个输入框有焦点，整个列表共用一份。
 */
export function useTypedModelId() {
  const idOnFocus = useRef<string | null>(null);
  return (onTyped: (id: string) => void) => ({
    onFocus: (event: FocusEvent<HTMLInputElement>) => {
      idOnFocus.current = event.currentTarget.value;
    },
    onBlur: (event: FocusEvent<HTMLInputElement>) => {
      const before = idOnFocus.current;
      idOnFocus.current = null;
      const id = event.currentTarget.value;
      if (before === null || id === before || !id.trim()) return;
      onTyped(id);
    },
  });
}

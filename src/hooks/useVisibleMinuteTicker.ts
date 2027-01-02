import { useEffect, useState } from "react";
import { focusManager } from "@tanstack/react-query";

/** Pure display clock. Native window visibility is already wired to focusManager. */
export function useVisibleMinuteTicker(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let timer: number | undefined;
    const sync = (visible: boolean) => {
      if (timer !== undefined) window.clearInterval(timer);
      timer = undefined;
      if (visible) {
        setNow(Date.now());
        timer = window.setInterval(() => setNow(Date.now()), 30_000);
      }
    };
    const unsubscribe = focusManager.subscribe(sync);
    sync(focusManager.isFocused());
    return () => {
      unsubscribe();
      if (timer !== undefined) window.clearInterval(timer);
    };
  }, []);
  return now;
}

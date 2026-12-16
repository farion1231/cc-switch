import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";

type Row = { id: string };
type PickMode = "replace" | "toggle" | "range";

export function useInstalledSkillSelection(
  rows: readonly Row[],
  search: string,
  statusFilter: string,
  sourceFilter: string,
) {
  const [selected, setSelected] = useState(() => new Set<string>());
  const indexById = useMemo(
    () => new Map(rows.map(({ id }, index) => [id, index])),
    [rows],
  );
  const visible = useRef({ rows, indexById, selected });
  visible.current = { rows, indexById, selected };

  const anchor = useRef<{ id: string; checked: boolean } | null>(null);
  const range = useRef<{ rows: readonly Row[]; before: Set<string> } | null>(
    null,
  );
  const resetRange = useCallback(() => {
    anchor.current = null;
    range.current = null;
  }, []);

  useLayoutEffect(() => {
    resetRange();
  }, [search, statusFilter, sourceFilter, resetRange]);

  const pick = useCallback(
    (id: string, checked: boolean, mode: PickMode, fromId = id) => {
      const { rows, indexById, selected } = visible.current;
      if (mode === "range") {
        const end = indexById.get(id);
        const saved = anchor.current;
        const start = indexById.get(saved?.id ?? fromId);
        if (end !== undefined && start !== undefined) {
          const fill = saved?.checked ?? checked;
          anchor.current = { id: rows[start].id, checked: fill };
          // Preserve the selection outside the range, including when Shift
          // navigation reverses direction and the range gets shorter.
          const currentRange =
            range.current?.rows === rows
              ? range.current
              : { rows, before: selected };
          range.current = currentRange;
          const next = new Set(currentRange.before);
          for (let i = Math.min(start, end); i <= Math.max(start, end); i++) {
            if (fill) next.add(rows[i].id);
            else next.delete(rows[i].id);
          }
          setSelected(next);
          return;
        }
      }
      anchor.current = { id, checked };
      range.current = null;
      setSelected((prev) => {
        if (mode === "replace") return new Set([id]);
        const next = new Set(prev);
        if (checked) next.add(id);
        else next.delete(id);
        return next;
      });
    },
    [],
  );

  const setVisibleSelection = useCallback(
    (checked: boolean) => {
      resetRange();
      const { rows } = visible.current;
      setSelected((prev) => {
        const next = new Set(prev);
        for (const { id } of rows) {
          if (checked) next.add(id);
          else next.delete(id);
        }
        return next;
      });
    },
    [resetRange],
  );

  const clear = useCallback(() => {
    resetRange();
    setSelected(new Set());
  }, [resetRange]);

  return {
    selected,
    setSelected,
    indexById,
    pick,
    setVisibleSelection,
    clear,
    resetRange,
  };
}

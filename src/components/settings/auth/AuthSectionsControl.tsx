import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import {
  DndContext,
  KeyboardSensor,
  PointerSensor,
  closestCenter,
  useSensor,
  useSensors,
  type DragEndEvent,
  type Modifier,
} from "@dnd-kit/core";
import {
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { GripVertical, RotateCcw, SlidersHorizontal } from "lucide-react";
import { ProviderIcon } from "@/components/ProviderIcon";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { workbuddyAppName, workbuddyEdition } from "@/config/workbuddy";
import { useVisibleApps } from "@/hooks/useVisibleApps";
import { settingsApi, type AuthCenterTarget } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query/queries";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type { Settings } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  reorderAuthSections,
  resolveAuthSections,
  toggleAuthSectionHidden,
  type AuthSectionMeta,
} from "./authSectionOrder";

type AuthSectionPatch = Partial<
  Pick<Settings, "hiddenAuthSections" | "authSectionOrder">
>;

// Keep row dragging strictly vertical and bounded inside the scrollable list.
const verticalDragModifiers: Modifier[] = [
  ({ transform, draggingNodeRect, containerNodeRect }) => {
    if (!draggingNodeRect || !containerNodeRect) {
      return { ...transform, x: 0 };
    }
    const minY = containerNodeRect.top - draggingNodeRect.top;
    const maxY = containerNodeRect.bottom - draggingNodeRect.bottom;
    return {
      ...transform,
      x: 0,
      y: Math.min(Math.max(transform.y, minY), maxY),
    };
  },
];

interface SortableSectionRowProps {
  section: AuthSectionMeta;
  displayName: string;
  visible: boolean;
  disabled: boolean;
  onToggle: (visible: boolean) => void;
}

function SortableSectionRow({
  section,
  displayName,
  visible,
  disabled,
  onToggle,
}: SortableSectionRowProps) {
  const { t } = useTranslation();
  const {
    attributes,
    listeners,
    setNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: section.target, disabled });

  const style = {
    transform: CSS.Transform.toString(transform),
    transition,
  };

  return (
    <div
      ref={setNodeRef}
      style={style}
      data-auth-section-row={section.target}
      className={cn(
        "flex items-center gap-2 rounded-md px-2 py-1.5 transition-colors hover:bg-surface-hover",
        isDragging && "z-10 bg-surface-hover shadow-sm ring-1 ring-border",
      )}
    >
      <button
        type="button"
        disabled={disabled}
        aria-label={t("authCenter.sections.dragHandle", {
          defaultValue: "Reorder {{service}}",
          service: displayName,
        })}
        className="flex h-6 w-5 shrink-0 cursor-grab items-center justify-center rounded text-fg-3 hover:text-fg-1 active:cursor-grabbing disabled:pointer-events-none disabled:opacity-40"
        {...attributes}
        {...listeners}
      >
        <GripVertical className="h-3.5 w-3.5" strokeWidth={1.75} />
      </button>
      <span
        aria-hidden="true"
        className="flex h-5 w-5 shrink-0 items-center justify-center text-fg-2"
      >
        <ProviderIcon
          icon={section.iconName}
          name={displayName}
          size={16}
          showFallback
        />
      </span>
      <span
        className={cn(
          "min-w-0 flex-1 truncate text-body",
          visible ? "text-fg-1" : "text-fg-3",
        )}
      >
        {displayName}
      </span>
      <Switch
        aria-label={t("authCenter.sections.toggleLabel", {
          defaultValue: "Show {{service}}",
          service: displayName,
        })}
        checked={visible}
        disabled={disabled}
        onCheckedChange={onToggle}
      />
    </div>
  );
}

export interface AuthSectionsControlProps {
  onHideSection?: (target: AuthCenterTarget) => void;
}

/**
 * Header control for customizing Auth Center service sections:
 * toggle individual services on/off and drag to reorder them.
 */
export function AuthSectionsControl({
  onHideSection,
}: AuthSectionsControlProps = {}) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const [open, setOpen] = useState(false);
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const pendingSavesRef = useRef(0);
  const rollbackRef = useRef<Settings | undefined>(undefined);

  const workbuddyName = workbuddyAppName(
    workbuddyEdition(settings, i18n.language),
  );

  const { visibleApps } = useVisibleApps(settings, i18n?.language);

  const { orderedEligible } = useMemo(
    () =>
      resolveAuthSections({
        visibleApps,
        managedApps: settings?.managedApps,
        appOrder: settings?.appOrder,
        authSectionOrder: settings?.authSectionOrder,
        hiddenAuthSections: settings?.hiddenAuthSections,
      }),
    [
      visibleApps,
      settings?.managedApps,
      settings?.appOrder,
      settings?.authSectionOrder,
      settings?.hiddenAuthSections,
    ],
  );

  const hiddenSet = useMemo(
    () => new Set(settings?.hiddenAuthSections ?? []),
    [settings?.hiddenAuthSections],
  );

  const hiddenEligibleCount = useMemo(
    () => orderedEligible.filter((s) => hiddenSet.has(s.target)).length,
    [orderedEligible, hiddenSet],
  );

  const hasCustomization =
    (settings?.hiddenAuthSections?.length ?? 0) > 0 ||
    (settings?.authSectionOrder?.length ?? 0) > 0;

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 5 } }),
    useSensor(KeyboardSensor, {
      coordinateGetter: sortableKeyboardCoordinates,
    }),
  );

  const commitPatch = (
    buildPatch: (base: Settings) => AuthSectionPatch | null,
  ) => {
    void queryClient.cancelQueries({ queryKey: ["settings"] });
    const previous = queryClient.getQueryData<Settings>(["settings"]);
    if (pendingSavesRef.current === 0) {
      rollbackRef.current = previous;
    }
    if (previous) {
      const optimisticPatch = buildPatch(previous);
      if (optimisticPatch) {
        queryClient.setQueryData<Settings>(["settings"], {
          ...previous,
          ...optimisticPatch,
        });
      }
    }

    pendingSavesRef.current += 1;
    saveChainRef.current = saveChainRef.current.then(async () => {
      try {
        const current = await settingsApi.get();
        const patch = buildPatch(current);
        if (patch) {
          const nextSettings: Settings = {
            ...current,
            ...patch,
          };
          await settingsApi.save(nextSettings);
          rollbackRef.current = nextSettings;
        }
      } catch (error) {
        if (rollbackRef.current && pendingSavesRef.current === 1) {
          queryClient.setQueryData(["settings"], rollbackRef.current);
        }
        toast.error(t("common.error"), {
          description: extractErrorMessage(error) || String(error),
        });
      } finally {
        pendingSavesRef.current -= 1;
        if (pendingSavesRef.current === 0) {
          rollbackRef.current = undefined;
          await queryClient.invalidateQueries({ queryKey: ["settings"] });
        }
      }
    });
  };

  const handleToggle = (target: AuthCenterTarget, visible: boolean) => {
    if (!settings) return;
    if (!visible) {
      onHideSection?.(target);
    }
    commitPatch((base) => ({
      hiddenAuthSections: toggleAuthSectionHidden(
        base.hiddenAuthSections,
        target,
        visible,
      ),
    }));
  };

  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!settings || !over || active.id === over.id) return;
    const activeTarget = active.id as AuthCenterTarget;
    const overTarget = over.id as AuthCenterTarget;
    const visibleOrder = orderedEligible.map((s) => s.target);
    if (
      !reorderAuthSections(
        visibleOrder,
        activeTarget,
        overTarget,
        settings.authSectionOrder,
      )
    ) {
      return;
    }
    commitPatch((base) => {
      const nextOrder = reorderAuthSections(
        visibleOrder,
        activeTarget,
        overTarget,
        base.authSectionOrder,
      );
      return nextOrder ? { authSectionOrder: nextOrder } : null;
    });
  };

  const handleReset = () => {
    if (!settings) return;
    commitPatch(() => ({
      hiddenAuthSections: undefined,
      authSectionOrder: undefined,
    }));
  };

  if (orderedEligible.length === 0) return null;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="regular"
          disabled={!settings}
        >
          <SlidersHorizontal className="h-4 w-4" strokeWidth={2} />
          {t("authCenter.sections.button", { defaultValue: "Customize" })}
          {hiddenEligibleCount > 0 && (
            <span className="ms-0.5 rounded-full bg-surface-hover px-1.5 text-badge text-fg-2">
              {orderedEligible.length - hiddenEligibleCount}/
              {orderedEligible.length}
            </span>
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-72 p-3">
        <div className="mb-2 flex items-start justify-between gap-2">
          <div className="min-w-0">
            <p className="m-0 text-body font-medium text-fg-1">
              {t("authCenter.sections.title", {
                defaultValue: "Displayed services",
              })}
            </p>
            <p className="m-0 mt-0.5 text-caption text-fg-2">
              {t("authCenter.sections.hint", {
                defaultValue: "Drag to reorder, toggle to show or hide.",
              })}
            </p>
          </div>
          {hasCustomization && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              onClick={handleReset}
              className="shrink-0"
            >
              <RotateCcw className="h-3.5 w-3.5" strokeWidth={2} />
              {t("authCenter.sections.reset", { defaultValue: "Reset" })}
            </Button>
          )}
        </div>
        <DndContext
          sensors={sensors}
          modifiers={verticalDragModifiers}
          collisionDetection={closestCenter}
          onDragEnd={handleDragEnd}
        >
          <SortableContext
            items={orderedEligible.map((s) => s.target)}
            strategy={verticalListSortingStrategy}
          >
            <div className="flex max-h-80 flex-col gap-0.5 overflow-x-hidden overflow-y-auto">
              {orderedEligible.map((section) => (
                <SortableSectionRow
                  key={section.target}
                  section={section}
                  displayName={
                    section.target === "workbuddy_account"
                      ? workbuddyName
                      : section.name
                  }
                  visible={!hiddenSet.has(section.target)}
                  disabled={!settings}
                  onToggle={(visible) => handleToggle(section.target, visible)}
                />
              ))}
            </div>
          </SortableContext>
        </DndContext>
      </PopoverContent>
    </Popover>
  );
}

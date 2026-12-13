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

interface SortableSectionRowProps {
  section: AuthSectionMeta;
  visible: boolean;
  disabled: boolean;
  onToggle: (visible: boolean) => void;
}

function SortableSectionRow({
  section,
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
          service: section.name,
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
          name={section.name}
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
        {section.name}
      </span>
      <Switch
        aria-label={t("authCenter.sections.toggleLabel", {
          defaultValue: "Show {{service}}",
          service: section.name,
        })}
        checked={visible}
        disabled={disabled}
        onCheckedChange={onToggle}
      />
    </div>
  );
}

/**
 * Header control for customizing Auth Center service sections:
 * toggle individual services on/off and drag to reorder them.
 */
export function AuthSectionsControl() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const [open, setOpen] = useState(false);
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());

  const { orderedEligible } = useMemo(
    () =>
      resolveAuthSections({
        visibleApps: settings?.visibleApps,
        appOrder: settings?.appOrder,
        authSectionOrder: settings?.authSectionOrder,
        hiddenAuthSections: settings?.hiddenAuthSections,
      }),
    [
      settings?.visibleApps,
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
    patch: Partial<Pick<Settings, "hiddenAuthSections" | "authSectionOrder">>,
  ) => {
    const previous = queryClient.getQueryData<Settings>(["settings"]);
    if (previous) {
      queryClient.setQueryData<Settings>(["settings"], {
        ...previous,
        ...patch,
      });
    }

    saveChainRef.current = saveChainRef.current.then(async () => {
      try {
        const current = await settingsApi.get();
        await settingsApi.save({
          ...current,
          ...patch,
        });
      } catch (error) {
        if (previous) {
          queryClient.setQueryData(["settings"], previous);
        }
        toast.error(t("common.error"), {
          description: extractErrorMessage(error) || String(error),
        });
      } finally {
        await queryClient.invalidateQueries({ queryKey: ["settings"] });
      }
    });
  };

  const handleToggle = (target: AuthCenterTarget, visible: boolean) => {
    if (!settings) return;
    const latest = queryClient.getQueryData<Settings>(["settings"]) ?? settings;
    const nextHidden = toggleAuthSectionHidden(
      latest.hiddenAuthSections,
      target,
      visible,
    );
    commitPatch({ hiddenAuthSections: nextHidden });
  };

  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!settings || !over || active.id === over.id) return;
    const latest = queryClient.getQueryData<Settings>(["settings"]) ?? settings;
    const nextOrder = reorderAuthSections(
      orderedEligible.map((s) => s.target),
      active.id as AuthCenterTarget,
      over.id as AuthCenterTarget,
      latest.authSectionOrder,
    );
    if (!nextOrder) return;
    commitPatch({ authSectionOrder: nextOrder });
  };

  const handleReset = () => {
    if (!settings) return;
    commitPatch({
      hiddenAuthSections: undefined,
      authSectionOrder: undefined,
    });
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
          collisionDetection={closestCenter}
          onDragEnd={handleDragEnd}
        >
          <SortableContext
            items={orderedEligible.map((s) => s.target)}
            strategy={verticalListSortingStrategy}
          >
            <div className="flex max-h-80 flex-col gap-0.5 overflow-y-auto">
              {orderedEligible.map((section) => (
                <SortableSectionRow
                  key={section.target}
                  section={section}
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

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import type { ClaudeModelGeneration } from "@/config/claudeModelGenerations";

/**
 * 模型代数输入框：可以下拉选，也可以直接填。
 *
 * 输入框显示已知代数的展示名（`5.5`），下拉项回填规范值（`5-5`）；
 * 填了列表外的值就原样保留，交给 applyGeneration 拼模型 ID。
 */
export function GenerationCombobox({
  id,
  value,
  options,
  placeholder,
  ariaLabel,
  title,
  onCommit,
}: {
  id: string;
  value: string;
  options: ClaudeModelGeneration[];
  placeholder: string;
  ariaLabel: string;
  title?: string;
  onCommit: (generation: string) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const displayValue =
    options.find((option) => option.value === value)?.label ?? value;
  const [draft, setDraft] = useState(displayValue);

  useEffect(() => {
    setDraft(displayValue);
  }, [displayValue]);

  const commit = () => {
    const next = draft.trim().replace(/[._]/g, "-");
    if (next === value) return;
    if (!next) return;
    onCommit(next);
  };

  return (
    <div className="flex gap-1">
      <Input
        id={id}
        value={draft}
        placeholder={placeholder}
        aria-label={ariaLabel}
        autoComplete="off"
        className="min-w-0 flex-1"
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commit();
          }
        }}
      />
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            variant="outline"
            size="icon"
            className="shrink-0"
            aria-label={ariaLabel}
            title={title}
          >
            <ChevronDown className="h-4 w-4" />
          </Button>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          sideOffset={4}
          collisionPadding={8}
          className="z-[200] w-40 p-0"
        >
          <Command label={ariaLabel}>
            <CommandList className="max-h-64">
              <CommandEmpty>
                {t("providerForm.modelGenerationEmpty", {
                  defaultValue: "没有匹配的代数",
                })}
              </CommandEmpty>
              <CommandGroup>
                {options.map((option) => (
                  <CommandItem
                    key={option.value}
                    value={`${option.label} ${option.value}`}
                    onSelect={() => {
                      setDraft(option.label);
                      onCommit(option.value);
                      setOpen(false);
                    }}
                  >
                    {option.label}
                  </CommandItem>
                ))}
              </CommandGroup>
            </CommandList>
          </Command>
        </PopoverContent>
      </Popover>
    </div>
  );
}

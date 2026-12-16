import { useId } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDownUp, ListFilter, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  catalogValue,
  facetOptions,
  periods,
  repositoryLabel,
  type CatalogController,
  type CatalogEntry,
  type SortField,
} from "./catalog";

interface CatalogControlsProps<T> {
  catalog: CatalogController<T>;
  labels?: Partial<Record<SortField, string>>;
  facetLabel?: (facet: string, value: string) => string;
}

export function CatalogControls<T>({
  catalog,
  labels,
  facetLabel,
}: CatalogControlsProps<T>) {
  const { t } = useTranslation();
  const sortLabel = (field: SortField) =>
    labels?.[field] ?? t(`catalog.sort.${field}`);
  const filterCount =
    Object.keys(catalog.preferences.filters).length +
    Number(catalog.preferences.period !== "any");
  const holder = useId();
  const filterLabel = catalog.facets.length
    ? t("catalog.filters")
    : t("catalog.recency");
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Select
        value={catalog.preferences.sort}
        onValueChange={(sort) =>
          catalog.set({ sort: sort as SortField, reverse: false })
        }
      >
        <SelectTrigger
          aria-label={t("catalog.sortBy")}
          className="max-w-[13rem] gap-2"
        >
          <ArrowDownUp aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {catalog.sortFields.map((field) => (
            <SelectItem key={field} value={field}>
              {sortLabel(field)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {catalog.preferences.sort !== "default" && (
        <Button
          type="button"
          size="icon-compact"
          variant={catalog.preferences.reverse ? "neutral" : "quiet"}
          aria-label={t("catalog.reverse")}
          aria-pressed={catalog.preferences.reverse}
          title={t("catalog.reverse")}
          onClick={() => catalog.set({ reverse: !catalog.preferences.reverse })}
        >
          <ArrowDownUp aria-hidden="true" className="h-3.5 w-3.5" />
        </Button>
      )}
      <Popover>
        <PopoverTrigger asChild>
          <Button
            type="button"
            variant="neutral"
            className={catalog.filtersActive ? "bg-subtle" : undefined}
            size="compact"
            aria-label={
              filterCount ? `${filterLabel} (${filterCount})` : filterLabel
            }
          >
            <ListFilter aria-hidden="true" className="h-3.5 w-3.5" />
            {filterLabel}
            {filterCount ? ` (${filterCount})` : ""}
          </Button>
        </PopoverTrigger>
        <PopoverContent
          align="start"
          className="grid w-[min(20rem,calc(100vw-2rem))] gap-3 p-3"
        >
          {catalog.dateFields.length > 1 && (
            <FilterSelect
              id={`${holder}-date`}
              label={t("catalog.dateField")}
              value={catalog.preferences.recentBy}
              options={catalog.dateFields.map((field) => [
                field,
                sortLabel(field),
              ])}
              onChange={(value) =>
                catalog.set({
                  recentBy: value as typeof catalog.preferences.recentBy,
                })
              }
            />
          )}
          <FilterSelect
            id={`${holder}-period`}
            label={
              catalog.dateFields.length === 1
                ? sortLabel(catalog.dateFields[0])
                : t("catalog.recency")
            }
            value={catalog.preferences.period}
            options={periods.map((value) => [
              value,
              t(`catalog.period.${value}`),
            ])}
            onChange={(period) => catalog.set({ period })}
          />
          {catalog.facets.map((facet) => {
            const options = facetOptions(catalog.entries, facet);
            const selection = catalog.preferences.filters[facet];
            if (!options.length && !selection) return null;
            if (selection && !options.some(([value]) => value === selection))
              options.push([selection, 0]);
            return (
              <FilterSelect
                key={facet}
                id={`${holder}-${facet}`}
                label={t(`catalog.facet.${facet}`)}
                value={selection ? `value:${selection}` : "all"}
                options={[
                  ["all", t("catalog.all")],
                  ...options.map(([value, count]): [string, string] => [
                    `value:${value}`,
                    `${facetLabel?.(facet, value) ?? (facet === "repository" ? repositoryLabel(value) : value)} (${count})`,
                  ]),
                ]}
                onChange={(value) => {
                  const filters = { ...catalog.preferences.filters };
                  if (value === "all") delete filters[facet];
                  else filters[facet] = value.slice(6);
                  catalog.set({ filters });
                }}
              />
            );
          })}
          {catalog.filtersActive && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              onClick={catalog.clear}
              className="justify-self-start"
            >
              {t("catalog.clearFilters")}
            </Button>
          )}
        </PopoverContent>
      </Popover>
      {(catalog.loading || catalog.coverage) && (
        <span
          role="status"
          className="flex items-center gap-1 text-caption text-fg-2"
          title={t("catalog.coverageHelp")}
        >
          {catalog.loading && (
            <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
          )}
          {t(
            catalog.loading ? "catalog.loading" : `catalog.${catalog.coverage}`,
          )}
        </span>
      )}
    </div>
  );
}

function FilterSelect({
  id,
  label,
  value,
  options,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  options: [string, string][];
  onChange: (value: string) => void;
}) {
  return (
    <div className="grid min-w-0 gap-1">
      <label htmlFor={id} className="text-caption font-medium text-fg-2">
        {label}
      </label>
      <Select value={value} onValueChange={onChange}>
        <SelectTrigger id={id}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent className="max-w-[min(25rem,calc(100vw-2rem))]">
          {options.map(([key, text]) => (
            <SelectItem key={key} value={key}>
              {text}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

export function CatalogValue<T>({
  entry,
  catalog,
}: {
  entry: CatalogEntry<T>;
  catalog: CatalogController<T>;
}) {
  const { t, i18n } = useTranslation();
  const { sort, recentBy, period } = catalog.preferences;
  const field =
    sort === "default" || sort === "name"
      ? period === "any"
        ? "default"
        : recentBy
      : sort;
  const value = catalogValue(entry, field, catalog.metrics);
  if (field === "default") return null;
  if (value === undefined) {
    return (
      <span
        className="shrink-0 text-caption text-fg-3"
        title={t("catalog.unknownValue")}
      >
        —
      </span>
    );
  }
  const text =
    typeof value === "string"
      ? value
      : ["date", "added", "activity"].includes(field)
        ? new Intl.DateTimeFormat(i18n.language, {
            dateStyle: "medium",
          }).format(value)
        : new Intl.NumberFormat(i18n.language).format(value);
  return (
    <span
      className="max-w-32 shrink-0 truncate text-caption tabular-nums text-fg-2"
      title={`${t(`catalog.sort.${field}`)}: ${text}`}
    >
      {text}
    </span>
  );
}

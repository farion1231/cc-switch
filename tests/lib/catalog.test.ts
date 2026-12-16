import { describe, expect, it } from "vitest";
import {
  facetOptions,
  mcpNpmPackage,
  repositoryKey,
  selectCatalogEntries,
  timestamp,
  type CatalogEntry,
} from "@/components/catalog/catalog";

const now = Date.UTC(2026, 11, 16);
const week = 7 * 86_400_000;
const defaults = {
  sort: "default",
  reverse: false,
  period: "any",
  recentBy: "date",
  filters: {},
} as const;
const entries: CatalogEntry<string>[] = [
  {
    item: "Z",
    name: "Zeta",
    repository: "github.com/example/zeta",
    date: now,
    facets: { app: ["claude", "codex"], status: "enabled" },
  },
  {
    item: "A",
    name: "Alpha",
    repository: "github.com/example/alpha",
    date: now - 2 * week,
    facets: { app: ["codex"], status: "enabled" },
  },
  { item: "B", name: "Beta", source: "local", facets: { status: "disabled" } },
];
const items = (rows: CatalogEntry<string>[]) => rows.map(({ item }) => item);

describe("catalog sorting and filters", () => {
  it("sorts by actual repository and puts unreported metrics last in either direction", () => {
    const metrics = {
      "github.com/example/zeta": { stars: 3 },
      "github.com/example/alpha": { stars: 0 },
    };
    expect(
      items(selectCatalogEntries(entries, { ...defaults, sort: "repository" })),
    ).toEqual(["A", "Z", "B"]);
    expect(
      items(
        selectCatalogEntries(entries, { ...defaults, sort: "stars" }, metrics),
      ),
    ).toEqual(["Z", "A", "B"]);
    expect(
      items(
        selectCatalogEntries(
          entries,
          { ...defaults, sort: "stars", reverse: true },
          metrics,
        ),
      ),
    ).toEqual(["A", "Z", "B"]);
  });

  it("combines date, app and status filters and distinguishes unknown date from old", () => {
    const filters = { app: "codex", status: "enabled" };
    expect(
      items(
        selectCatalogEntries(
          entries,
          { ...defaults, filters, period: "7" },
          {},
          now,
        ),
      ),
    ).toEqual(["Z"]);
    expect(
      items(
        selectCatalogEntries(
          entries,
          { ...defaults, period: "unknown" },
          {},
          now,
        ),
      ),
    ).toEqual(["B"]);
    expect(
      items(
        selectCatalogEntries(
          entries,
          { ...defaults, period: "older" },
          {},
          now,
        ),
      ),
    ).toEqual([]);
    expect(facetOptions(entries, "app")).toEqual([
      ["claude", 1],
      ["codex", 2],
    ]);
  });

  it("retains numeric rank order and accepts epoch seconds and ISO dates", () => {
    const ranked = entries.map((entry, i) => ({
      ...entry,
      trending: [18, 2, 6][i],
    }));
    expect(
      items(selectCatalogEntries(ranked, { ...defaults, sort: "trending" })),
    ).toEqual(["A", "B", "Z"]);
    expect(timestamp(now / 1000)).toBe(now);
    expect(timestamp(new Date(now).toISOString())).toBe(now);
    expect(timestamp(0)).toBeUndefined();
  });

  it("extracts repository coordinates and only recognized direct npm specs", () => {
    expect(repositoryKey("git+https://github.com/Owner/Repo.git")).toBe(
      "github.com/owner/repo",
    );
    expect(repositoryKey("https://gitlab.com/group/team/repo/-/issues")).toBe(
      "gitlab.com/group/team/repo",
    );
    expect(
      repositoryKey("https://username:secret@github.com/owner/repo"),
    ).toBeUndefined();
    expect(
      mcpNpmPackage("npx", ["-y", "@acme/tool@1", "--env", "secret"]),
    ).toBe("@acme/tool");
    expect(mcpNpmPackage("cmd", ["/c", "npx", "-y", "test-mcp"])).toBe(
      "test-mcp",
    );
    expect(
      mcpNpmPackage("npx", ["https://example.test/private"]),
    ).toBeUndefined();
    expect(mcpNpmPackage("node", ["some-file"])).toBeUndefined();
  });
});

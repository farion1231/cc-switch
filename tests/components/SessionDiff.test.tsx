import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import {
  SessionDiff,
  parseDiff,
} from "@/components/sessions/reader/SessionDiff";
import { buildTextDiff } from "@/lib/textDiff";

describe("SessionDiff split view", () => {
  it("preserves decrement and increment statements inside a generated hunk", () => {
    render(
      <SessionDiff
        text={buildTextDiff("-- counter;", "++ counter;")}
        sideBySide
      />,
    );
    const cells = within(screen.getByRole("table")).getAllByRole("cell");
    expect(cells).toHaveLength(2);
    expect(cells[0]).toHaveTextContent("-- counter;");
    expect(cells[1]).toHaveTextContent("++ counter;");
  });
  it("aligns removals, additions and unchanged lines in two numbered columns", () => {
    render(
      <SessionDiff
        text={"@@ -1,3 +1,4 @@\n shared\n-old\n+new\n+inserted\n tail"}
        sideBySide
      />,
    );
    const rows = within(screen.getByRole("table")).getAllByRole("row");
    expect(within(rows[1]).getAllByRole("cell")[0]).toHaveTextContent("old");
    expect(within(rows[1]).getAllByRole("cell")[1]).toHaveTextContent("new");
    expect(within(rows[2]).getAllByRole("cell")[0]).toBeEmptyDOMElement();
    expect(within(rows[2]).getAllByRole("cell")[1]).toHaveTextContent(
      "inserted",
    );
    expect(within(rows[3]).getAllByRole("cell")[0]).toHaveTextContent("3");
    expect(within(rows[3]).getAllByRole("cell")[1]).toHaveTextContent("4");
  });

  it("keeps unified mode as the default", () => {
    render(<SessionDiff text={"@@ -1 +1 @@\n-old\n+new"} />);
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.getByText("old")).toBeInTheDocument();
    expect(screen.getByText("new")).toBeInTheDocument();
  });

  it("keeps file headers across unified diffs, git diffs and apply_patch files", () => {
    const git =
      "diff --git a/one b/one\n--- a/one\n+++ b/one\n@@ -1 +1 @@\n-old\n+new\ndiff --git a/two b/two\n--- a/two\n+++ b/two\n@@ -1 +1 @@\n-before\n+after";
    const patch =
      "*** Begin Patch\n*** Update File: one\n@@\n-old\n+new\n*** Update File: two\n@@\n-before\n+after\n*** End Patch";
    const unified = git.replace(/^diff --git.*\n/gm, "");
    for (const text of [git, unified, patch]) {
      expect(parseDiff(text).filter((line) => line.type === "file")).toEqual([
        { type: "file", path: "one" },
        { type: "file", path: "two" },
      ]);
    }
  });
});

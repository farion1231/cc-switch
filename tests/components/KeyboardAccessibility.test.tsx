import { render, screen } from "@testing-library/react";
import { Check } from "lucide-react";
import { describe, expect, it } from "vitest";
import { Button, IconButton } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";

describe("Keyboard accessibility for shared controls", () => {
  it("gives controls a common keyboard focus style and accessible names", () => {
    render(
      <>
        <Button>Save</Button>
        <IconButton label="Confirm rename">
          <Check aria-hidden="true" />
        </IconButton>
        <Input aria-label="Provider name" />
        <Textarea aria-label="Notes" />
        <Switch aria-label="Enable backup" />
        <Select>
          <SelectTrigger aria-label="Sync type">
            <SelectValue placeholder="WebDAV" />
          </SelectTrigger>
        </Select>
      </>,
    );

    expect(screen.getByRole("button", { name: "Save" })).toHaveClass(
      "focus-ring",
    );
    const confirm = screen.getByRole("button", { name: "Confirm rename" });
    expect(confirm).toHaveClass("focus-ring");
    expect(confirm).toHaveAttribute("type", "button");
    expect(screen.getByRole("textbox", { name: "Provider name" })).toHaveClass(
      "focus-ring",
    );
    expect(screen.getByRole("textbox", { name: "Notes" })).toHaveClass(
      "focus-ring",
    );
    expect(screen.getByRole("switch", { name: "Enable backup" })).toHaveClass(
      "focus-ring",
    );
    expect(screen.getByRole("combobox", { name: "Sync type" })).toHaveClass(
      "focus-ring",
    );
  });

  it("supports native labels on select triggers", () => {
    render(
      <>
        <label htmlFor="backup-format">Backup format</label>
        <Select>
          <SelectTrigger id="backup-format">
            <SelectValue placeholder="Choose" />
          </SelectTrigger>
        </Select>
      </>,
    );

    const select = screen.getByRole("combobox", { name: "Backup format" });
    expect(select.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  });
});

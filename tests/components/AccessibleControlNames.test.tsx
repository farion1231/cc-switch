import { render, screen } from "@testing-library/react";
import { Check } from "lucide-react";
import { describe, expect, it } from "vitest";
import { IconButton } from "@/components/ui/button";
import { Select, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";

describe("Accessible names for shared controls", () => {
  it("exposes names for icon buttons, switches, and select triggers", () => {
    render(
      <>
        <IconButton label="Confirm rename">
          <Check aria-hidden="true" />
        </IconButton>
        <Switch aria-label="Enable backup" />
        <Select>
          <SelectTrigger aria-label="Sync type">
            <SelectValue placeholder="WebDAV" />
          </SelectTrigger>
        </Select>
      </>,
    );

    const confirm = screen.getByRole("button", { name: "Confirm rename" });
    expect(confirm).toHaveAttribute("type", "button");
    expect(confirm.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    const backupSwitch = screen.getByRole("switch", { name: "Enable backup" });
    expect(backupSwitch.querySelector("span")).toHaveAttribute(
      "aria-hidden",
      "true",
    );
    expect(
      screen.getByRole("combobox", { name: "Sync type" }),
    ).toBeInTheDocument();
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

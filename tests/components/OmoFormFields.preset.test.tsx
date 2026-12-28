import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { OmoFormFields } from "@/components/providers/forms/OmoFormFields";
import { renderWithQueryClient } from "../utils/testQueryClient";

describe("OMO Slim preset selection", () => {
  const fields = {
    preset: "work",
    presets: {
      work: { orchestrator: { model: "example/one" } },
      home: { extends: "work", oracle: { model: "example/two" } },
    },
    disabled_mcps: ["calendar"],
  };

  function form(json: string, isSlim = true) {
    const onAgentsChange = vi.fn();
    const onOtherFieldsStrChange = vi.fn();
    const view = (value: string) => (
      <OmoFormFields
        isSlim={isSlim}
        modelOptions={[]}
        agents={{ orchestrator: { model: "example/override" } }}
        onAgentsChange={onAgentsChange}
        otherFieldsStr={value}
        onOtherFieldsStrChange={onOtherFieldsStrChange}
      />
    );
    const { rerender } = renderWithQueryClient(view(json));
    return {
      onAgentsChange,
      onOtherFieldsStrChange,
      update: (value: string) => rerender(view(value)),
    };
  }

  it("only updates preset and reflects changes made in the JSON editor", async () => {
    Element.prototype.scrollIntoView = vi.fn();
    const user = userEvent.setup();
    const { onAgentsChange, onOtherFieldsStrChange, update } = form(
      JSON.stringify(fields),
    );
    const trigger = screen.getByRole("combobox", { name: "omo.slimPreset" });
    expect(trigger).toHaveTextContent("work");
    await user.click(trigger);
    await user.click(await screen.findByRole("option", { name: "home" }));
    expect(onOtherFieldsStrChange).toHaveBeenCalledTimes(1);
    const next = onOtherFieldsStrChange.mock.calls[0][0];
    expect(JSON.parse(next)).toEqual({ ...fields, preset: "home" });
    expect(onAgentsChange).not.toHaveBeenCalled();
    update(next);
    expect(trigger).toHaveTextContent("home");
    update("{");
    expect(
      screen.queryByRole("combobox", { name: "omo.slimPreset" }),
    ).toBeNull();
    expect(onOtherFieldsStrChange).toHaveBeenCalledTimes(1);
  });

  it("does not offer Slim presets for regular OMO or malformed preset maps", () => {
    form(JSON.stringify(fields), false);
    form(JSON.stringify({ presets: ["work"] }));
    form(JSON.stringify({ presets: { "": {}, bad: null } }));
    expect(
      screen.queryByRole("combobox", { name: "omo.slimPreset" }),
    ).toBeNull();
  });
});

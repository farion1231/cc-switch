import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CodexConfigSection } from "@/components/providers/forms/CodexConfigSections";

vi.mock("@/components/JsonEditor", () => ({ default: () => null }));

const windowOption = (size: "500K" | "1M") =>
  screen.getByLabelText(`codexConfig.contextWindow${size}`);
const limit = () => screen.getByLabelText(/codexConfig.autoCompactLimit/);

describe("Codex context window presets", () => {
  it("switches windows and their defaults, then removes both overrides", () => {
    const onChange = vi.fn();
    const original =
      'model = "example"\n[profiles.work]\nmodel_context_window = 128000\n';
    render(<CodexConfigSection value={original} onChange={onChange} />);
    expect(limit()).toBeDisabled();

    fireEvent.click(windowOption("500K"));
    expect(windowOption("500K")).toBeChecked();
    expect(limit()).toHaveValue("450000");
    expect(onChange).toHaveBeenLastCalledWith(
      expect.stringContaining(
        "model_context_window = 500000\nmodel_auto_compact_token_limit = 450000",
      ),
    );

    fireEvent.click(windowOption("1M"));
    expect(windowOption("500K")).not.toBeChecked();
    expect(limit()).toHaveValue("900000");
    fireEvent.click(windowOption("500K"));
    expect(windowOption("1M")).not.toBeChecked();
    expect(limit()).toHaveValue("450000");
    fireEvent.click(windowOption("500K"));
    expect(limit()).toBeDisabled();
    expect(onChange).toHaveBeenLastCalledWith(original);
  });

  it("reads 500K from TOML and preserves a compatible custom threshold", () => {
    const onChange = vi.fn();
    render(
      <CodexConfigSection
        value={
          "model_context_window = 500_000\nmodel_auto_compact_token_limit = 420000\n"
        }
        onChange={onChange}
      />,
    );
    expect(windowOption("500K")).toBeChecked();
    expect(limit()).toBeEnabled();
    expect(limit()).toHaveValue("420000");
    fireEvent.click(windowOption("1M"));
    expect(onChange).toHaveBeenLastCalledWith(
      "model_context_window = 1000000\nmodel_auto_compact_token_limit = 420000\n",
    );
  });
});

import { useState } from "react";
import { describe, expect, it } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";

import {
  TokenLimitInput,
  normalizeTokenLimitInput,
} from "@/components/providers/forms/shared/TokenLimitInput";

describe("normalizeTokenLimitInput", () => {
  it.each([
    ["128000", "128000"],
    ["128k", "128000"],
    ["128 K", "128000"],
    ["1.5m", "1500000"],
    ["1M", "1000000"],
    ["1,048,576", "1048576"],
    ["128000.5", "128000"],
    ["16,384.25", "16384"],
    ["0", ""],
    ["007", "7"],
    ["-1", "1"],
    ["", ""],
    ["abc", ""],
  ])("%s → %s", (raw, expected) => {
    expect(normalizeTokenLimitInput(raw)).toBe(expected);
  });
});

function Harness({ error, id }: { error?: string; id?: string }) {
  const [value, setValue] = useState("");
  return (
    <>
      <TokenLimitInput
        kind="context"
        id={id}
        value={value}
        onChange={setValue}
        error={error}
      />
      <output data-testid="stored">{value}</output>
    </>
  );
}

describe("TokenLimitInput", () => {
  it("stores only positive integer strings", () => {
    render(<Harness />);
    const input = screen.getByRole("textbox", { name: "上下文窗口" });
    expect(input).toHaveAttribute("inputmode", "numeric");
    expect(input).toHaveAttribute("placeholder", "例如 128000");

    fireEvent.change(input, { target: { value: "200k" } });
    expect(screen.getByTestId("stored")).toHaveTextContent("200000");
    expect(input).toHaveValue("200000");

    fireEvent.change(input, { target: { value: "0" } });
    expect(input).toHaveValue("");
  });

  it("shows the caller's error under the box without remounting it", () => {
    const { rerender } = render(<Harness />);
    const input = screen.getByRole("textbox", { name: "上下文窗口" });
    input.focus();
    rerender(<Harness error="必填" />);
    expect(screen.getByText("必填")).toBeInTheDocument();
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(input).toHaveFocus();
  });

  it("leaves the accessible name to a linked label when it has an id", () => {
    render(
      <>
        <label htmlFor="limit">Max prompt</label>
        <Harness id="limit" />
      </>,
    );
    expect(
      screen.getByRole("textbox", { name: "Max prompt" }),
    ).toBeInTheDocument();
  });
});

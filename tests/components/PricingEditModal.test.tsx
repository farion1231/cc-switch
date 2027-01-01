import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { PricingEditModal } from "@/components/usage/PricingEditModal";
import { formatPrice } from "@/lib/modelsDevPricing";
import type { ModelPricing } from "@/types/usage";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: string | { defaultValue?: string }) =>
      typeof options === "string" ? options : (options?.defaultValue ?? key),
  }),
}));

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}));

const updatePricing = vi.hoisted(() => vi.fn());
vi.mock("@/lib/query/usage", () => ({
  useUpdateModelPricing: () => ({
    mutateAsync: updatePricing,
    isPending: false,
  }),
}));

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    children,
    footer,
  }: {
    children: React.ReactNode;
    footer?: React.ReactNode;
  }) => (
    <div>
      {children}
      {footer}
    </div>
  ),
}));

const model: ModelPricing = {
  modelId: "deepseek-v4",
  displayName: "DeepSeek V4",
  inputCostPerMillion: "1",
  outputCostPerMillion: "3",
  cacheReadCostPerMillion: "0.0028",
  cacheCreationCostPerMillion: "0",
};

describe("PricingEditModal", () => {
  it("keeps manual editing available and waits for a catalog before showing import", () => {
    const { rerender } = render(
      <PricingEditModal open model={model} onClose={() => {}} isNew />,
    );
    expect(screen.getByLabelText("模型 ID")).toBeEnabled();
    expect(
      screen.queryByRole("button", { name: /导入/ }),
    ).not.toBeInTheDocument();
    rerender(
      <PricingEditModal
        open
        model={model}
        onClose={() => {}}
        isNew
        source="modelinfo.dev"
      />,
    );
    expect(
      screen.getByText("从 modelinfo.dev 导入", { selector: "button" }),
    ).toBeEnabled();
  });

  it("saves a model whose imported prices have six decimals", async () => {
    const prices = {
      inputCostPerMillion: formatPrice(0.449149),
      outputCostPerMillion: formatPrice(1.347447),
      cacheReadCostPerMillion: formatPrice(0.044915),
      cacheCreationCostPerMillion: formatPrice(0.185547),
    };
    render(
      <PricingEditModal
        open
        model={{ ...model, ...prices }}
        onClose={() => {}}
      />,
    );
    fireEvent.change(screen.getByLabelText("显示名称"), {
      target: { value: "Renamed" },
    });
    // 点按钮才会走浏览器自己的表单校验，直接触发 submit 事件测不出来
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(updatePricing).toHaveBeenCalledWith({
        modelId: "deepseek-v4",
        displayName: "Renamed",
        inputCost: "0.449149",
        outputCost: "1.347447",
        cacheReadCost: "0.044915",
        cacheCreationCost: "0.185547",
      }),
    );
  });

  it("accepts precise cache read cost like 0.0028", () => {
    render(<PricingEditModal open model={model} onClose={() => {}} />);

    const cacheReadInput = document.getElementById(
      "cacheReadCost",
    ) as HTMLInputElement;
    expect(cacheReadInput.value).toBe("0.0028");
    expect(cacheReadInput.checkValidity()).toBe(true);
  });

  it("allows user to input sub-cent prices via change event", () => {
    render(<PricingEditModal open model={model} onClose={() => {}} isNew />);

    const cacheReadInput = document.getElementById(
      "cacheReadCost",
    ) as HTMLInputElement;

    fireEvent.change(cacheReadInput, { target: { value: "0.0015" } });
    expect(cacheReadInput.value).toBe("0.0015");
  });

  it("focuses displayName when modelId is pre-filled in add mode and modelId when empty", () => {
    const { unmount } = render(
      <PricingEditModal open model={model} onClose={() => {}} isNew />,
    );
    expect(screen.getByLabelText("模型 ID")).toHaveValue("deepseek-v4");
    expect(screen.getByLabelText("显示名称")).toHaveFocus();
    unmount();

    render(
      <PricingEditModal
        open
        model={{ ...model, modelId: "", displayName: "" }}
        onClose={() => {}}
        isNew
      />,
    );
    expect(screen.getByLabelText("模型 ID")).toHaveFocus();
  });
});

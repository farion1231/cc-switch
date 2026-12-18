import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { useForm, type UseFormReturn } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { BasicFormFields } from "@/components/providers/forms/BasicFormFields";
import { Form } from "@/components/ui/form";
import type { ProviderFormData } from "@/lib/schemas/provider";
import { pngDataUri } from "../fixtures/customIcon";
import { server } from "../msw/server";

const { normalizeIconDataUri, toastError } = vi.hoisted(() => ({
  normalizeIconDataUri: vi.fn<(dataUri: string) => Promise<string>>(),
  toastError: vi.fn(),
}));

vi.mock("@/utils/customIcon", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/utils/customIcon")>();
  return { ...actual, normalizeIconDataUri };
});

vi.mock("@/lib/toast", () => ({
  toast: {
    error: toastError,
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
  },
}));

vi.mock("@/components/ProviderIcon", () => ({
  ProviderIcon: ({ icon }: { icon?: string }) => (
    <div data-testid="provider-icon" data-icon={icon ?? ""} />
  ),
}));

vi.mock("@/components/IconPicker", () => ({
  IconPicker: () => <div data-testid="icon-picker" />,
}));

const NORMALIZED_ICON = pngDataUri(96, 96);
const DOWNLOADED_DATA_URI = "data:image/x-icon;base64,AAAA";

const defaultValues: Partial<ProviderFormData> = {
  name: "原供应商",
  notes: "",
  websiteUrl: "https://example.com",
  icon: "claude",
  iconColor: "#123456",
};

function renderBasicForm(overrides: Partial<ProviderFormData> = {}) {
  let formApi!: UseFormReturn<ProviderFormData>;

  function TestForm() {
    const form = useForm<ProviderFormData>({
      defaultValues: { ...defaultValues, ...overrides },
    });
    formApi = form;
    return (
      <Form {...form}>
        <BasicFormFields form={form} />
      </Form>
    );
  }

  const rendered = render(<TestForm />);
  return { ...rendered, getForm: () => formApi, TestForm };
}

function mockFetchSiteIcon(
  respond: (url: string) => Promise<Response> | Response,
) {
  const requests: string[] = [];
  server.use(
    http.post("http://tauri.local/fetch_site_icon", async ({ request }) => {
      const { url } = (await request.json()) as { url: string };
      requests.push(url);
      return respond(url);
    }),
  );
  return requests;
}

function fetchButton() {
  return screen.getByRole("button", { name: "获取网站图标" });
}

describe("BasicFormFields website icon fetch", () => {
  beforeEach(() => {
    normalizeIconDataUri.mockReset();
    toastError.mockReset();
  });

  it("only requests an icon after the user clicks the button", async () => {
    const requests = mockFetchSiteIcon(() =>
      HttpResponse.json(DOWNLOADED_DATA_URI),
    );

    renderBasicForm();
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(requests).toEqual([]);
    expect(fetchButton()).toBeEnabled();
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
  });

  it("previews the fetched icon and applies it only after confirmation", async () => {
    const requests = mockFetchSiteIcon(() =>
      HttpResponse.json(DOWNLOADED_DATA_URI),
    );
    normalizeIconDataUri.mockResolvedValue(NORMALIZED_ICON);
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());

    const preview = await screen.findByRole("group", { name: "预览" });
    expect(requests).toEqual(["https://example.com"]);
    expect(normalizeIconDataUri).toHaveBeenCalledWith(DOWNLOADED_DATA_URI);
    expect(within(preview).getByTestId("provider-icon")).toHaveAttribute(
      "data-icon",
      NORMALIZED_ICON,
    );
    // 预览阶段不改当前图标
    expect(getForm().getValues("icon")).toBe("claude");
    expect(getForm().getValues("iconColor")).toBe("#123456");

    fireEvent.click(
      within(preview).getByRole("button", { name: "使用此图标" }),
    );

    expect(getForm().getValues("icon")).toBe(NORMALIZED_ICON);
    expect(getForm().getValues("iconColor")).toBe("");
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
  });

  it("keeps the current icon when the user cancels the preview", async () => {
    mockFetchSiteIcon(() => HttpResponse.json(DOWNLOADED_DATA_URI));
    normalizeIconDataUri.mockResolvedValue(NORMALIZED_ICON);
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());
    const preview = await screen.findByRole("group", { name: "预览" });

    fireEvent.click(within(preview).getByRole("button", { name: "取消" }));

    expect(getForm().getValues("icon")).toBe("claude");
    expect(getForm().getValues("iconColor")).toBe("#123456");
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
  });

  it("keeps the current icon and reports not found when the backend finds none", async () => {
    mockFetchSiteIcon(
      () => new HttpResponse("providerIcon.notFound", { status: 500 }),
    );
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith("未找到可用的网站图标"),
    );
    expect(normalizeIconDataUri).not.toHaveBeenCalled();
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
    expect(getForm().getValues("icon")).toBe("claude");
  });

  it("reports an invalid website address and never converts or applies anything", async () => {
    mockFetchSiteIcon(
      () => new HttpResponse("providerIcon.invalidUrl", { status: 500 }),
    );
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith("请输入有效的 https 网站地址"),
    );
    expect(normalizeIconDataUri).not.toHaveBeenCalled();
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
    expect(getForm().getValues("icon")).toBe("claude");
  });

  it("keeps the current icon when the downloaded image cannot be converted", async () => {
    mockFetchSiteIcon(() => HttpResponse.json(DOWNLOADED_DATA_URI));
    normalizeIconDataUri.mockRejectedValue(new Error("tainted canvas"));
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());

    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith("获取网站图标失败"),
    );
    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
    expect(getForm().getValues("icon")).toBe("claude");
  });

  it("disables the action when no website URL is filled in", () => {
    const requests = mockFetchSiteIcon(() =>
      HttpResponse.json(DOWNLOADED_DATA_URI),
    );

    renderBasicForm({ websiteUrl: "   " });

    expect(fetchButton()).toBeDisabled();
    fireEvent.click(fetchButton());
    expect(requests).toEqual([]);
  });

  it("clears the preview when the website URL changes", async () => {
    mockFetchSiteIcon(() => HttpResponse.json(DOWNLOADED_DATA_URI));
    normalizeIconDataUri.mockResolvedValue(NORMALIZED_ICON);
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());
    await screen.findByRole("group", { name: "预览" });

    const input = screen.getByLabelText("provider.websiteUrl");
    fireEvent.change(input, {
      target: { value: "https://other.example.com" },
    });
    fireEvent.blur(input);

    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
    expect(getForm().getValues("icon")).toBe("claude");
  });

  it("ignores an in-flight result when the URL changes", async () => {
    let release!: (response: Response) => void;
    const requests = mockFetchSiteIcon(
      () => new Promise<Response>((resolve) => (release = resolve)),
    );
    normalizeIconDataUri.mockResolvedValue(NORMALIZED_ICON);
    const { getForm } = renderBasicForm();

    fireEvent.click(fetchButton());
    await waitFor(() => expect(requests).toEqual(["https://example.com"]));

    const input = screen.getByLabelText("provider.websiteUrl");
    fireEvent.change(input, { target: { value: "https://other.example.com" } });
    fireEvent.blur(input);

    // URL 已变，旧请求的结果返回后不能弹出预览
    release(HttpResponse.json(DOWNLOADED_DATA_URI));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(screen.queryByRole("group", { name: "预览" })).toBeNull();
    expect(getForm().getValues("icon")).toBe("claude");
  });
});

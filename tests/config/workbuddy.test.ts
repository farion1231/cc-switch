import { describe, expect, it } from "vitest";
import {
  workbuddyAppName,
  workbuddyEdition,
  workbuddyEditionFromDomain,
} from "@/config/workbuddy";

describe("WorkBuddy edition selection", () => {
  it.each(["zh", "zh-CN", "zh-TW", "zh-Hant"])(
    "defaults %s to China",
    (language) => {
      expect(workbuddyEdition(undefined, language)).toBe("cn");
    },
  );

  it.each(["en", "ja", "tr"])("defaults %s to international", (language) => {
    expect(workbuddyEdition(undefined, language)).toBe("global");
  });

  it("keeps a manual choice when the language changes", () => {
    expect(
      workbuddyEdition({ workbuddyEdition: "global", language: "zh" }),
    ).toBe("global");
    expect(workbuddyEdition({ workbuddyEdition: "cn", language: "en" })).toBe(
      "cn",
    );
  });

  it("maps edition display names and auth domains", () => {
    expect(workbuddyAppName("cn")).toBe("WorkBuddy");
    expect(workbuddyAppName("global")).toBe("WorkBuddy AI");
    expect(workbuddyEditionFromDomain("workbuddy")).toBe("cn");
    expect(workbuddyEditionFromDomain("workbuddy-ai")).toBe("global");
  });
});

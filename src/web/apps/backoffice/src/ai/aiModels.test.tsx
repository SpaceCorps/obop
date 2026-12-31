import { describe, expect, it } from "vite-plus/test";
import { modelMaker, modelName, shortModelName } from "./model.ts";

describe("the names of models of two makers", () => {
  it("reads a GPT id as its name", () => {
    expect(modelName("gpt-6-luna")).toBe("GPT-6 Luna");
    expect(modelName("gpt-6.2-sol")).toBe("GPT-6.2 Sol");
    expect(modelName("gpt-4o-mini")).toBe("GPT-4o Mini");
    expect(shortModelName("gpt-6.2-sol")).toBe("GPT-6.2 Sol");
    expect(modelName("claude-opus-5-6")).toBe("Claude Opus 5.6");
    expect(modelName("some/other:model")).toBe("some/other:model");
  });
  it("says who made it", () => {
    expect([modelMaker("claude-haiku-5-5"), modelMaker("chat-latest"), modelMaker("x")]).toEqual([
      "Claude",
      "ChatGPT",
      null,
    ]);
  });
});

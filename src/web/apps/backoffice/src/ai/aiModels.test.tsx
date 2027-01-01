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
  it("keeps the proxy visible when two services offer the same model", () => {
    expect(modelName("studio#gpt-6-luna")).toBe("studio · GPT-6 Luna");
    expect(shortModelName("north#claude-opus-5-6")).toBe("north · Claude Opus 5.6");
    expect(modelMaker("studio#gpt-6-luna")).toBe("ChatGPT");
  });
  it("says who made it", () => {
    expect([modelMaker("claude-haiku-5-5"), modelMaker("chat-latest"), modelMaker("x")]).toEqual([
      "Claude",
      "ChatGPT",
      null,
    ]);
  });
});

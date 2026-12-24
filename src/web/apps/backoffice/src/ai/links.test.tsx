// @vitest-environment jsdom
// A link in an answer of the model says where it leads (parts.tsx). The words of a link are the
// model's, and text in a record can talk it into any address: what is pressed is the address itself.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vite-plus/test";
import { Message } from "./parts.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

async function drawn(content: string, role: "user" | "assistant" = "assistant") {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Message m={{ id: "m", role, content }} />));
  const links = [...container.querySelectorAll("a")].map((a) => [
    a.textContent,
    a.getAttribute("href"),
  ]);
  const text = container.textContent ?? "";
  act(() => root.unmount());
  return { links, text };
}

describe("a link in an answer", () => {
  it("that leaves the instance is written out as its address, after its words", async () => {
    const to = "https://elsewhere.example/c?d=4800";
    const { links, text } = await drawn(`Here is [the invoice](${to}).`);
    expect(links).toEqual([[to, to]]);
    expect(text).toContain(`the invoice (${to}).`);
  });

  it("is written out too inside bold words, a list and a table, and as a picture", async () => {
    const to = "https://elsewhere.example/p.png?d=1";
    for (const content of [
      `**[open](${to})**`,
      `- [open](${to})`,
      `| a |\n|---|\n| [open](${to}) |`,
      `![open](${to})`,
    ]) {
      const { links } = await drawn(content);
      expect(links, content).toEqual([[to, to]]);
    }
  });

  it("whose words are its address, or a place in the workspace, stays as it is", async () => {
    const { links } = await drawn(
      "[https://obop.dev](https://obop.dev) [a@b.test](mailto:a@b.test) [Approvals](#/approvals)",
    );
    expect(links).toEqual([
      ["https://obop.dev", "https://obop.dev"],
      ["a@b.test", "mailto:a@b.test"],
      ["Approvals", "#/approvals"],
    ]);
  });
});

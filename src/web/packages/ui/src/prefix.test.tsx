// @vitest-environment jsdom
// The label inside the control (`prefixLabel`, `PrefixBox`): the name is drawn in front of the value
// and the <label> stays as the accessible name, visually hidden.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { Input, PrefixBox, Select } from "./primitives.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});
const show = (el: React.ReactElement) => act(() => root.render(el));
const prefixes = () => container.querySelectorAll(".field-prefix");

const lang = (extra: Record<string, unknown> = {}) => (
  <Select label="Language" {...extra}>
    <option>English</option>
    <option>Deutsch</option>
  </Select>
);

describe("Select", () => {
  it("draws the label inside the box and keeps the label as an sr-only name", () => {
    show(lang());
    const wrap = container.querySelector(".select-wrap")!;
    expect(wrap.classList.contains("has-prefix")).toBe(true);
    expect(wrap.querySelector(".field-prefix-text")?.textContent).toBe("Language");
    const label = container.querySelector("label")!;
    expect(label.classList.contains("sr-only")).toBe(true);
    expect(label.textContent).toBe("Language");
  });

  it("finds the control by its label, and the prefix is aria-hidden", () => {
    show(lang());
    const sel = container.querySelector("select")!;
    const label = container.querySelector("label")!;
    expect(label.htmlFor).toBe(sel.id);
    expect(sel.labels?.[0]).toBe(label);
    expect(container.querySelector(".field-prefix")!.getAttribute("aria-hidden")).toBe("true");
    // the name is said once: only the label counts
    expect([...sel.labels!].map((l) => l.textContent)).toEqual(["Language"]);
  });

  it("prefixLabel={false} keeps the label above and draws no prefix", () => {
    show(lang({ prefixLabel: false }));
    expect(prefixes().length).toBe(0);
    expect(container.querySelector(".has-prefix")).toBeNull();
    expect(container.querySelector("label")!.classList.contains("sr-only")).toBe(false);
  });

  it("keeps a label that is not a string above the control", () => {
    show(
      <Select label={<b>Language</b>}>
        <option>English</option>
      </Select>,
    );
    expect(prefixes().length).toBe(0);
    expect(container.querySelector("label")!.classList.contains("sr-only")).toBe(false);
  });

  it("puts the required asterisk in the prefix", () => {
    show(lang({ required: true }));
    expect(container.querySelector(".field-prefix .req")?.textContent).toBe("*");
  });

  it("keeps aria-invalid, the error and the has-prefix box when it has an error", () => {
    show(lang({ error: "Pick one" }));
    expect(container.querySelector("select")!.getAttribute("aria-invalid")).toBe("true");
    expect(container.querySelector(".select-wrap.has-prefix")).not.toBeNull();
    expect(container.querySelector(".error")?.textContent).toContain("Pick one");
    expect(container.querySelector(".field")!.classList.contains("has-error")).toBe(true);
  });

  it("keeps the box when disabled", () => {
    show(lang({ disabled: true }));
    expect(container.querySelector("select")!.disabled).toBe(true);
    expect(container.querySelector(".select-wrap.has-prefix")).not.toBeNull();
  });
});

describe("Input", () => {
  it("has no prefix for a text input by default", () => {
    show(<Input label="Name" />);
    expect(prefixes().length).toBe(0);
    expect(container.querySelector("label")!.classList.contains("sr-only")).toBe(false);
  });

  it.each(["date", "number", "time", "datetime-local"])("prefixes type=%s by default", (type) => {
    show(<Input label="When" type={type} />);
    expect(
      container.querySelector(".control-wrap.has-prefix .field-prefix-text")?.textContent,
    ).toBe("When");
    expect(container.querySelector("label")!.classList.contains("sr-only")).toBe(true);
    const input = container.querySelector("input")!;
    expect(input.labels?.[0]?.textContent).toBe("When");
  });

  it("prefixLabel forces a prefix on a text input and {false} removes it from a date", () => {
    show(<Input label="Name" prefixLabel />);
    expect(prefixes().length).toBe(1);
    show(<Input label="When" type="date" prefixLabel={false} />);
    expect(prefixes().length).toBe(0);
  });

  it("keeps aria-invalid and the box on an error and when disabled", () => {
    show(<Input label="Qty" type="number" error="Too many" disabled />);
    const input = container.querySelector("input")!;
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.disabled).toBe(true);
    expect(container.querySelector(".control-wrap.has-prefix")).not.toBeNull();
  });
});

describe("PrefixBox", () => {
  it("wraps a bare select and leaves its aria-label as the name", () => {
    show(
      <PrefixBox text="Status" required title="Set by the server">
        <select aria-label="Status">
          <option>Open</option>
        </select>
      </PrefixBox>,
    );
    const box = container.querySelector(".control-wrap.has-prefix")!;
    const sel = box.querySelector("select")!;
    expect(sel.getAttribute("aria-label")).toBe("Status");
    const p = box.querySelector(".field-prefix")!;
    expect(p.getAttribute("aria-hidden")).toBe("true");
    expect(p.getAttribute("title")).toBe("Set by the server");
    expect(p.querySelector(".req")).not.toBeNull();
  });
});

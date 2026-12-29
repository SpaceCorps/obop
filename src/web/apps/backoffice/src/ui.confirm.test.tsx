// @vitest-environment jsdom
// D8: a confirm question opened before a change of language words its default buttons when it is
// drawn, so they follow the new language.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { ConfirmDialog, type ConfirmRequest } from "./ui.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;

beforeEach(async () => {
  provideCatalogue("en", {});
  provideCatalogue("de", { Discard: "Verwerfen", "Keep editing": "Weiter bearbeiten" });
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  act(() => root.unmount());
  container.remove();
  await setLanguage("en", false);
});

it("words the default buttons in the language of the moment (D8)", async () => {
  const req: ConfirmRequest = { message: "Leave?", resolve: () => {} };
  await act(async () => root.render(<ConfirmDialog req={req} />));
  const buttons = () => [...document.querySelectorAll("button")].map((b) => b.textContent);
  expect(buttons()).toEqual(expect.arrayContaining(["Keep editing", "Discard"]));
  await setLanguage("de", false);
  await act(async () => root.render(<ConfirmDialog req={{ ...req }} />));
  expect(buttons()).toEqual(expect.arrayContaining(["Weiter bearbeiten", "Verwerfen"]));
});

it("offers to save before discarding, as the primary button (U106)", async () => {
  let ran = 0;
  const req: ConfirmRequest = {
    message: "Your changes are not saved yet.",
    confirmLabel: "Discard changes",
    cancelLabel: "Keep editing",
    save: { label: "Save and continue", run: () => ran++ },
    resolve: () => {},
  };
  await act(async () => root.render(<ConfirmDialog req={req} />));
  expect(document.querySelector('[role="alertdialog"]')?.textContent).toContain(
    "Save your changes?",
  );
  const buttons = [...document.querySelectorAll<HTMLButtonElement>('[role="alertdialog"] button')];
  expect(buttons.map((b) => b.textContent)).toEqual([
    "Keep editing",
    "Discard changes",
    "Save and continue",
  ]);
  expect(document.activeElement).toBe(buttons[2]);
  await act(async () => buttons[2]!.click());
  expect(ran).toBe(1);
});

it("keeps Discard and Save together, so Save is never alone on a line", async () => {
  const req: ConfirmRequest = {
    message: "Your changes are not saved yet.",
    save: { label: "Save and continue", run: () => {} },
    resolve: () => {},
  };
  await act(async () => root.render(<ConfirmDialog req={req} />));
  const [keep, discard, save] = [
    ...document.querySelectorAll<HTMLButtonElement>('[role="alertdialog"] button'),
  ];
  expect(discard!.parentElement).toBe(save!.parentElement);
  expect(keep!.parentElement).not.toBe(save!.parentElement);
});

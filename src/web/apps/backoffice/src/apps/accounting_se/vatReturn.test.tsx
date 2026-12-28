// @vitest-environment jsdom
// The VAT report says what holds it back in plain words (U066): each VAT code that is not
// complete by its code and name, why the button is grey, and every reason of a refused compute
// that the server writes in machine words (vat.rs).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { search } from "../../api.ts";
import { serverMessage } from "../../serverMessage.ts";
import { VatReturnPanel } from "./VatReturn.tsx";
import { problemText } from "./vatProblems.ts";

const data = vi.hoisted(() => ({ token: "t", mutations: 0, notify: vi.fn(), changed: vi.fn() }));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: vi.fn(),
  call: vi.fn(),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const CODES = [
  { id: "c1", code: "IT", label: "Import, goods", vat_box_id: "b10" },
  {
    id: "c2",
    code: "MP3",
    label: "Output VAT 25",
    tax_id: "t1",
    vat_box_id: "b10",
    base_box_id: "b05",
    base_side: "credit",
  },
  { id: "c3", code: "EU", label: "Sales abroad", tax_id: "t2", base_box_id: "b35" },
  {
    id: "c4",
    code: "S25",
    label: "Sales 25",
    tax_id: "t3",
    base_box_id: "b05",
    base_side: "debit",
  },
];

describe("a draft VAT report with VAT codes that are not complete", () => {
  it("names each code, says what it lacks and why the button is grey", async () => {
    vi.mocked(search).mockImplementation((async (_: string, model: string) => ({
      rows: model === "accounting_se_vat_code" ? CODES : [],
      total: 0,
    })) as never);
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    const props = {
      row: { id: "r1", state: "draft", vat_to_pay: 0 },
      fields: [],
      busy: false,
    } as unknown as Parameters<typeof VatReturnPanel>[0];
    await act(async () => {
      root.render(<VatReturnPanel {...props} />);
      await new Promise((done) => setTimeout(done, 0));
    });
    const links = [...container.querySelectorAll("a.vat-code")];
    expect(links.map((a) => a.textContent)).toEqual([
      "IT Import, goods",
      "MP3 Output VAT 25",
      "EU Sales abroad",
    ]);
    expect(container.textContent).toContain(
      "Choose a tax for these VAT codes, then the report can be computed.",
    );
    const button = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Compute from ledger",
    )!;
    expect(button.disabled).toBe(true);
    const why = document.getElementById(button.getAttribute("aria-describedby") ?? "");
    expect(why?.textContent).toBe("First complete the VAT codes named above.");
    act(() => root.unmount());
    container.remove();
  });
});

// The sentences as vat.rs writes them, each with what the person reads.
describe("the reasons of a refused computation", () => {
  const boxes = [{ id: "box-uuid", box: "05" }];
  it.each([
    [
      "code MP1: base_box_id names a box that does not exist",
      "VAT code MP1 names a box that does not exist.",
    ],
    [
      "code MP1: vat_box_id names a box that does not exist",
      "VAT code MP1 names a box that does not exist.",
    ],
    [
      "code IT: maps to a box but has no tax_id, so no ledger line can carry it",
      "VAT code IT feeds a box but has no tax.",
    ],
    [
      "code EU: base_box_id is set without base_side",
      "VAT code EU has a box for its base but no side for it.",
    ],
    [
      "code MP3: vat_box_id is set without vat_account_id and vat_side",
      "VAT code MP3 has a box for its VAT but no VAT account or no side for it.",
    ],
    [
      "codes MP1 and MP2 use the same tax_id, so a line cannot tell them apart",
      "VAT codes MP1 and MP2 use the same tax, so a line cannot tell them apart.",
    ],
    [
      "voucher A12 (rent): a line on a VAT account has no tax_id and the move does not point to exactly one code",
      "Voucher A12 (rent): a line on a VAT account names no tax, and the voucher does not point to one VAT code.",
    ],
    ["the sum of box box-uuid overflows", "The sum of box 05 is too large."],
    [
      "box 48 is marked not used but receives an amount",
      "Box 48 is marked not used, but an amount lands in it.",
    ],
    [
      "no VAT code maps to a box: create accounting_se_vat_box and accounting_se_vat_code rows first (the package seeds none)",
      "No VAT code names a box yet. Add VAT boxes and VAT codes first.",
    ],
  ])("%s", (server, shown) => {
    expect(problemText(server, boxes as never)).toBe(shown);
  });
});

// Approving or proposing a report that no longer computes answers with the same reasons in one
// message.
it("words the reasons of a refused approval", () => {
  expect(
    serverMessage(
      "not computed: code MP1: base_box_id is set without base_side; code IT: maps to a box but has no tax_id, so no ledger line can carry it",
    ),
  ).toBe(
    "VAT code MP1 has a box for its base but no side for it. VAT code IT feeds a box but has no tax.",
  );
});

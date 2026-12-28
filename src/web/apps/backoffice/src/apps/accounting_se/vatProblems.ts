// The reasons a VAT return is refused with that vat.rs writes in machine words, in the words of
// the person (U066). The compute button lists them; a refused proposal or approval of a report
// shows them through serverMessage.ts. The reasons about vouchers, currencies and tax codes
// (vat_text.rs) come from the server in the person's language already.
import { t } from "@obop/ui";
import type { Row } from "../../api.ts";

/** One reason of a refused computation in the person's words. */
export function problemText(x: string, boxes: readonly Row[] = []): string {
  let m: RegExpExecArray | null;
  if ((m = /^code (.+): maps to a box but has no tax_id/.exec(x)))
    return t("VAT code {code} feeds a box but has no tax.", { code: m[1]! });
  if ((m = /^code (.+): (?:base_box_id|vat_box_id) names a box that does not exist$/.exec(x)))
    return t("VAT code {code} names a box that does not exist.", { code: m[1]! });
  if ((m = /^code (.+): base_box_id is set without base_side$/.exec(x)))
    return t("VAT code {code} has a box for its base but no side for it.", { code: m[1]! });
  if ((m = /^code (.+): vat_box_id is set without vat_account_id and vat_side$/.exec(x)))
    return t("VAT code {code} has a box for its VAT but no VAT account or no side for it.", {
      code: m[1]!,
    });
  if ((m = /^codes (.+) and (.+) use the same tax_id, so a line cannot tell them apart$/.exec(x)))
    return t("VAT codes {first} and {second} use the same tax, so a line cannot tell them apart.", {
      first: m[1]!,
      second: m[2]!,
    });
  if (
    (m =
      /^voucher (.+): a line on a VAT account has no tax_id and the move does not point to exactly one code$/.exec(
        x,
      ))
  )
    return t(
      "Voucher {voucher}: a line on a VAT account names no tax, and the voucher does not point to one VAT code.",
      { voucher: m[1]! },
    );
  if ((m = /^the sum of box (.+) overflows$/.exec(x))) {
    // The server names the box by its record id.
    const box = boxes.find((b) => b.id === m![1]);
    return t("The sum of box {box} is too large.", { box: String(box?.box ?? m[1]) });
  }
  if ((m = /^box (.+) is marked not used but receives an amount$/.exec(x)))
    return t("Box {box} is marked not used, but an amount lands in it.", { box: m[1]! });
  if (x.startsWith("no VAT code maps to a box:"))
    return t("No VAT code names a box yet. Add VAT boxes and VAT codes first.");
  return x;
}

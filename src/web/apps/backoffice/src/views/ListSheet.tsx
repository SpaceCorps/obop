// A list on paper (U176): its title, what was searched for, and every record with the columns of
// the list, on the print sheet (PrintSheet), which is the only thing on the page.
import { PrintSheet } from "../apps/sales/PrintSheet.tsx";

export type SheetCell = { text: string; num: boolean };

export function ListSheet(p: {
  title: string;
  /** The search, in words. */
  search: string;
  heads: SheetCell[];
  rows: { id: string; cells: SheetCell[] }[];
}) {
  return (
    <PrintSheet className="list-print">
      <h1>{p.title}</h1>
      {p.search && <p>{p.search}</p>}
      <table>
        <thead>
          <tr>
            {p.heads.map((h, i) => (
              <th key={i} className={h.num ? "num" : undefined}>
                {h.text}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {p.rows.map((r) => (
            <tr key={r.id}>
              {r.cells.map((c, i) => (
                <td key={i} className={c.num ? "num" : undefined}>
                  {c.text}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </PrintSheet>
  );
}

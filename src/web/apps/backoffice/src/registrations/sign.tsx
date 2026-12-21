// The Sign app's additions to the record panel of a request (D92): the "Create signing link"
// button in the action row, the "Link to signed copy" button of a signed request, the note on who
// makes links, the evidence check of a signed request, the list of links of the request and the
// links to the signed copy of its Document.
import { registerRecordExtension, type RecordExtProps } from "../extensions.ts";
import { SignByLinkNote, SignEvidenceCheck, SignLinkAction, SignLinks } from "../SignLinks.tsx";
import { SignedCopyAction, SignedCopyLinks } from "../SignedCopy.tsx";
import { REQUEST_MODEL } from "../signLinks.ts";

registerRecordExtension(REQUEST_MODEL, {
  actions: [
    ({ row, fields, busy }: RecordExtProps) => (
      <SignLinkAction row={row} fields={fields} disabled={busy} />
    ),
    // On a signed request about a Document: the link to the signed copy (docs/SIGN.md).
    ({ row, busy }: RecordExtProps) => <SignedCopyAction row={row} disabled={busy} />,
  ],
  panels: [
    ({ row }: RecordExtProps) => <SignByLinkNote row={row} />,
    // The evidence check of a signed request sits above its links.
    ({ row }: RecordExtProps) => (
      <>
        <SignEvidenceCheck request={row} />
        <SignLinks request={row} />
        <SignedCopyLinks request={row} />
      </>
    ),
  ],
});

# Exporting a business

Use this export to take your business records to another system. Keep using encrypted backups and restore drills for disaster recovery. The export intentionally omits sign-in material, so `obop restore` cannot load it.

## Get the archive

1. An administrator grants the business owner `api.export_owner` in Customize → Security → People → Access → Other access. Accounts created with all groups on this version already have the grant. Administrator access by itself does not confer it.
2. Sign in as that person and complete the instance's normal sign-in checks. Start the export within five minutes. Agent tokens, device tokens, service keys, developer tokens and proposals cannot authorize this operation.
3. In Customize → Security, select **Export business**. Keep the tab open. Store the downloaded TAR file somewhere private. **The downloaded archive is unencrypted** and includes personal and financial records across the business, including records that normal lists deliberately hide.
4. To check the archive offline, run `obop business verify PATH.tar`. This streams the file and checks the per-file SHA-256 digests and attachment names without extracting anything. Compare the digest of the entire TAR file against the SHA-256 shown in the browser as a separate check. An internal digest cannot establish who created an archive.

For a large database, prefer the local CLI. Set `OBOP_DATABASE_URL` and supply the recent personal session via `OBOP_TOKEN` in the process environment. Keep the token out of command history. The CLI waits, streams to a new file, checks the complete archive digest and verifies its contents.

```sh
obop business export --output ./business.tar --wait
obop business verify ./business.tar
```

A stale session requires another sign-in. A partially written file after a disk error or interrupted local command should be treated as sensitive. A repeated command refuses to overwrite an existing file.

## API and resuming a download

Use the usual Authorization header with the same personal session for every request. Never send credentials in the command input. The equivalent typed commands are available through CLI, REST and MCP.

| Command | REST POST path | JSON body | Result |
| --- | --- | --- | --- |
| `business.export` | `/api/business/export` | `{}` | Job id, state and expiry |
| `business.status` | `/api/business/status` | `{"id":"…"}` | State, with byte count, number of chunks and archive SHA-256 when ready |
| `business.download` | `/api/business/download` | `{"id":"…","part":0}` | One base64-encoded part in `data` |

Poll until the state changes from `running` to `ready` or `failed`. Decode each part **separately** and concatenate in order from zero through `chunks - 1`. Re-request a missing part by its number. Check the resulting byte count and SHA-256. A request to `business.status` with no id only checks access.

The instance allows one export at a time and three starts per account per minute. Preparation runs in the requesting server process. If it stops before completing the archive, start another export. A completed archive is encrypted in the shared expiring store and accessible for up to two hours from the start. Revoking the grant or ending the session prevents further downloads. A sign-in in another browser cannot resume the job. Expired entries leave storage during normal expired-value cleanup. Request, completion, failure and first-part download events go to the security log.

## Archive contents and boundaries

- `records/<model>.ndjson` holds stored records for active models, one JSON object per line, preserving ids and references. The backend takes one record snapshot. There is no list CSV limit. The export includes security events and the history that exists for tracked records. Secret fields, undeclared data fields, key envelopes and authentication tables are excluded. Connections export with state `needs_reauth`.
- `attachments/<sha256>` holds the original bytes referenced by exported file and image fields. `attachments.json` lists filenames and content types. Attachment bytes are read after the snapshot and checked against the referenced hash. Missing or damaged files fail the job.
- `packages/<id>/obop.toml` contains installed package definitions. `settings.json`, when present, carries selected instance settings. `schema.json` describes record fields and references. `openapi.json` describes the instance commands. `manifest.json` lists the format, core version, active modules, record counts and file digests.
- The export does not copy cached values, credentials, queue internals, dormant model data or customer-owned SQL schemas. Review free text, uploads and authored manifests before sharing them. obop cannot identify secrets manually entered into ordinary business data. This format does not yet support round-trip import or checking accounting hash chains.

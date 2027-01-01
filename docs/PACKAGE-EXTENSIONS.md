# Package extensions

An installed package can put two kinds of named commands on a record. A **Wasm validator** checks one integer. A **remote command** sends selected fields to a fixed HTTPS endpoint as a signed webhook. Both are off until the operator grants that command on that database for the exact manifest. An ordinary X1 package still cannot declare network access.

## Try a validator

The [parcel package](../src/examples/extensions/parcel.toml) checks that the weight is at least 10 kg. Its second command demonstrates how to send a weight to a remote app. The example uses a reserved demonstration domain. Leave that command disabled.

From the Rust workspace, with the same database selected for every command, run

```sh
cargo build --locked -p obop-wasm-host --example obop-wasm-host
obop modules check examples/extensions/parcel.toml
obop modules plan examples/extensions/parcel.toml
obop modules install examples/extensions/parcel.toml
```

The plan lists the role, selected fields, destination, database ID and SHA-256 digest of the package including its labels. If it says the database is unassigned, initialise it with the usual migration process and repeat the plan. After installation an administrator can read the same details in the warnings from `obop call module get id=parcel`.

For local testing set `OBOP_WASM_HOST` to the absolute path of the executable under Cargo's `debug/examples` directory. For deployment, use an operator-controlled executable or launcher in an **isolated ext role** with a separate user, memory and CPU quotas, no network and no access to the service's files. The launcher must run the host in place and pass through its standard input, output and exit status. The application clears the environment. The operator supplies operating-system isolation. Building the application or installing a package does not configure this role.

Set `OBOP_EXTENSION_GRANTS` to a private TOML file outside the repository. Use the values from the reviewed plan for this database and this command.

```toml
[[allow]]
instance = "<database ID>"
command = "parcel.weigh"
manifest_sha256 = "<lowercase digest>"
```

The operator file is read on every invocation. Delete a grant to revoke it. An unreadable, invalid or ambiguous grant blocks execution. A change to the package, including labels, needs a fresh grant. Remove obsolete grants so a rollback cannot re-enable them. Restore drills and copies of a database may share its ID, so keep the grants file out of those environments.

Give the tester `parcel.user`, `parcel.scale` and `parcel.dispatch`. Create a parcel as that person. In the example the owner defaults to the caller. Use their normal authentication for each command and set `PARCEL_ID` to the ID returned by create.

```sh
obop call parcel create weight=12
obop call parcel weigh id="$PARCEL_ID"
```

The same command is available through `POST /api/parcel/weigh`, MCP and the record actions. A 12 kg parcel passes, a 9 kg parcel is rejected, and neither call changes the record. A second user cannot check another person's parcel. Changing the weight argument in a request cannot change what the validator sees. Only the stored value returned by the generated `get` is used. Agent calls go through proposal and human approval. Service accounts cannot run approval-required commands.

## Author a command

Declare up to 16 `[[model.extension]]` tables per package. Give each a unique command name, description, permission group, list of fields, and exactly one of `component` or `endpoint`. Command, model, field and row access all apply. Input fields must be populated, stored, non-personal, and classified as `none`. Use the security log to see starts and outcomes by actor, command, package digest and event ID. Payloads and signing keys stay out of those events.

For a validator, supply a base64-encoded WebAssembly component of at most 128 KiB. It exports `validate: func(value: s64) -> bool` and receives one `number` field. The equivalent source for the fixture is

```wat
(component
  (core module $m
    (func (export "f") (param i64) (result i32)
      local.get 0 i64.const 10 i64.ge_s))
  (core instance $i (instantiate $m))
  (func (export "validate") (param "value" s64) (result bool)
    (canon lift (core func $i "f"))))
```

The manifest gate checks encoding, component header and size. The host checks the full component and signature on invocation. Each call starts a separate process with no WASI or host imports. Its standard input is the little-endian signed 64-bit number followed by the raw component. Its only result is one byte (0 or 1). The runtime limits fuel to one million, guest memory to 8 MiB and execution to one 250 ms epoch. The parent allows one concurrent validator per process and stops the host after three seconds including compilation. These are explicit checks. A validator does not implicitly govern a create, edit or state transition.

For a remote app, declare one to sixteen fields of kind `text`, `select`, `number` or `bool`. List the exact DNS hosts in `module.network_destinations`. Do not put credentials in the package or URL. Use a fixed HTTPS URL without userinfo, query or fragment. Review the endpoint, the receiving organisation and the data classification before enabling it. For the package's new digest, add a separate grant with the extra field `webhook_secret` containing a distinct random signing key of at least 32 bytes. A Standard Webhooks `whsec_` key may be used. Share the key securely with the receiver.

The receiver gets a POST with Standard Webhooks signature, timestamp and ID headers. The example body is

```json
{"command":"parcel.send_weight","fields":{"weight":12}}
```

The receiving app should verify those headers and deduplicate by webhook ID. The connector client applies the instance host policy, outbound switch, DNS and address checks and redirect refusal. The instance flow switch also applies. The request is limited to 64 KiB, the response to 4 KiB and the client timeout to five seconds. A 2xx response means the remote application accepted the request. The command discards its response body. There is one attempt. On a timeout confirm receipt before trying again, since a new call has a new event ID.

This path supports operator-approved webhook receivers. A provider with its own OAuth flow, mailbox, queue, retry or inbound-event policy still needs its connector. No publisher UI, filesystem, generic HTTP or database API is exposed to components.

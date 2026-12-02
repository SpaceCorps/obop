#!/usr/bin/env bash
# Usage: deploy/compare-binaries.sh OLD_BIN NEW_BIN PACKAGES_DIR OUT_DIR
#   for example: deploy/compare-binaries.sh obop-before obop-after packages /tmp/compare
# Runs 35 command lines through two obop binaries, each in a fresh empty directory, and compares
# standard output, standard error and exit status byte for byte (D98, Evidence). Build both
# binaries with the same OBOP_BUILD_COMMIT, or the `--version` line differs on purpose. Prints one
# line per case and a total; exits 1 when a case differs. The databases are SQLite files that the
# binary creates in the empty directory and seeds with its own demo data (synthetic).
# A case that differs only in generated record ids (uuid version 7, new on every run) is reported
# as `ids` and counts as the same: two runs of one binary differ the same way.
OLD=$1; NEW=$2; PK=$3; OUT=$4
rm -rf "$OUT"; mkdir -p "$OUT"
WORK="$OUT/work"
DB="--db sqlite://t.db"
cases=(
  ""
  "--version"
  "nonsense"
  "modules check"
  "modules check $PK/accounting.toml"
  "modules check $PK/accounting.toml $PK/no-such-file.toml"
  "modules describe $PK/accounting.toml"
  "modules describe $PK/accounting.toml --json"
  "modules labels base sv"
  "modules labels no-such-target sv"
  "modules list $DB"
  "modules tree $DB"
  "modules tree crm $DB"
  "modules market $DB"
  "modules updates $DB"
  "commands --dev-auth $DB"
  "openapi"
  "call party list --dev-auth $DB"
  "call party get id=nonexistent --dev-auth $DB"
  "call nosuch list --dev-auth $DB"
  "call party list $DB"
  "migrate status $DB"
  "migrate verify $DB"
  "serve --addr not-an-address --dev-auth $DB"
  "serve --addr 0.0.0.0:0 --dev-auth $DB"
  "platform serve --provisioner bogus"
  "backup"
  "restore"
  "storage check $DB"
  "status incident list --dev-auth $DB"
  "admin users $DB"
  "admin sso status $DB"
  "import party no-such-file.csv --dev-auth $DB"
  "sequences backfill --dev-auth $DB"
  "mcp --dev-auth $DB"
)
mcp_in='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"party_list","arguments":{}}}
'
run_one() { # bin idx case dir
  local bin=$1 idx=$2 c=$3 d=$4
  rm -rf "$WORK"; mkdir -p "$WORK"; mkdir -p "$d"
  ( cd "$WORK" && env -i PATH="$PATH" SYSTEMROOT="${SYSTEMROOT:-}" TEMP="${TEMP:-}" TMP="${TMP:-}" \
      bash -c 'if [ "$3" = "mcp" ]; then printf "%s" "$4" | timeout 120 "$1" $2 >out.txt 2>err.txt; else timeout 120 "$1" $2 >out.txt 2>err.txt </dev/null; fi; echo $? >code.txt' _ "$bin" "$c" "${c%% *}" "$mcp_in" )
  cp "$WORK/out.txt" "$d/$idx.out"; cp "$WORK/err.txt" "$d/$idx.err"; cp "$WORK/code.txt" "$d/$idx.code"
}
# The same files after every uuid (version 7) is replaced by a fixed word.
norm() { sed -E 's/[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/<id>/g' "$1"; }
ids_only() { # prefix of the old files, prefix of the new files
  cmp -s "$1.code" "$2.code" && [ "$(norm "$1.out")" = "$(norm "$2.out")" ] && [ "$(norm "$1.err")" = "$(norm "$2.err")" ]
}
same=0; diff=0
for i in "${!cases[@]}"; do
  n=$(printf "%02d" $((i+1)))
  run_one "$OLD" "$n" "${cases[$i]}" "$OUT/old"
  run_one "$NEW" "$n" "${cases[$i]}" "$OUT/new"
  if cmp -s "$OUT/old/$n.out" "$OUT/new/$n.out" && cmp -s "$OUT/old/$n.err" "$OUT/new/$n.err" && cmp -s "$OUT/old/$n.code" "$OUT/new/$n.code"; then
    same=$((same+1)); echo "same  $n  exit=$(cat $OUT/old/$n.code)  out=$(wc -c <$OUT/old/$n.out)B err=$(wc -c <$OUT/old/$n.err)B  obop ${cases[$i]}" | cut -c1-150
  elif ids_only "$OUT/old/$n" "$OUT/new/$n"; then
    same=$((same+1)); echo "ids   $n  exit=$(cat $OUT/old/$n.code)  differs only in generated record ids  obop ${cases[$i]}" | cut -c1-150
  else
    diff=$((diff+1)); echo "DIFF  $n  old exit=$(cat $OUT/old/$n.code) new exit=$(cat $OUT/new/$n.code)  obop ${cases[$i]}"
  fi
done
echo "cases: ${#cases[@]}  same: $same  different: $diff"
[ "$diff" -eq 0 ]

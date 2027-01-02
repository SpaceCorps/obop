# Releasing obop

Releases use the core version in `src/Cargo.toml` (D55). A push of the matching
`vX.Y.Z` tag builds a **draft**. Signing keys remain on the release hosts.
Only the final archives go into the signed manifest. Use a clean staging
directory outside the source tree. Run these shell commands with Bash, GitHub
CLI and Cosign 3.

## What’s new in the back office

Add a short user-facing highlight and a screenshot of sample data to the version map in
`src/web/apps/backoffice/src/about/About.tsx` before tagging. Use the exact core version or
`module_id@version` for a package demo. Package release notes come from the installed manifest’s
`changelog`. This is public display text for anyone who can see that module. Keep personal data
and operational details out of it. Only bundled pictures appear in About. Administrators can
also read cached release notes for the running version.

Settings → About shows the current software and previous highlights. After a successful metadata
refresh, the bell links to upgrades since the previous visit by this account in this browser.
The first visit establishes a baseline. Version 0.2.8 also shows one notice on that first
visit because earlier versions saved no history. Opening About clears the unread badge.

Under Debug an administrator can enable the bug shortcut for everyone with
`bug_reports` in the instance settings. Its default is on only at `spacecorps-obop.sliplane.app`.
The reporter reviews the page image locally and can cover private details or discard the picture.
Opening GitHub sends the comment and core version in a draft URL and copies the optional PNG
for pasting. Only the reporter publishes the issue. Public disclosure cannot be undone.

## Build and sign

1. After CI passes, tag the selected merge commit on main. Push only that tag.
   Wait for all six native builds and the two web packages in the release run.
   Rerun failed jobs before signing. A rebuild replaces any previous signature
   on that archive.
2. Download the draft. Check each checksum and verify each build attestation
   against the tag and the exact commit **before** extracting or signing.

```bash
set -euo pipefail
export GH_REPO=SpaceCorps/obop
tag=v0.2.5 # substitute the selected version
commit=$(git rev-parse "$tag^{commit}")
identity="https://github.com/$GH_REPO/.github/workflows/release.yml@refs/tags/$tag"
gh release download "$tag" --pattern 'obop-*'
for file in obop-*.tar.gz obop-*.zip obop-*.tgz; do
  sha256sum -c "$file.sha256"
  gh attestation verify "$file" -R "$GH_REPO" --cert-identity "$identity" --source-digest "$commit"
done
```

3. Sign each Windows executable with the publisher's Azure Artifact Signing
   public trust profile, SHA-256 and an RFC 3161 SHA-256 timestamp. Check the
   publisher and timestamp with `signtool verify /pa /v /tw`.
4. On the Mac, sign both executables using Developer ID Application with
   hardened runtime and a secure timestamp. Check each with
   `codesign --verify --strict --verbose=2`. Submit the signed tools in a ZIP
   with `xcrun notarytool submit --wait` and require Accepted. Keep the
   notarization submission ID. The executables are standalone command-line
   tools. Return them in their original tar.gz layout with executable mode.
5. Check the signed archives again, including their versions and the original
   LICENSE, NOTICE and README. Leave Linux and web packages unchanged. Replace
   only the four signed archives and their checksum files on the draft. Run
   the following in the staging directory after repacking.

```bash
for file in obop-*.zip obop-*-apple-darwin.tar.gz; do
  sha256sum "$file" > "$file.sha256"
  gh release upload "$tag" "$file" "$file.sha256" --clobber
done
sha256sum obop-*.tar.gz obop-*.zip obop-*.tgz | LC_ALL=C sort -k2 > SHA256SUMS
test "$(wc -l < SHA256SUMS)" -eq 8
gh workflow run release.yml --ref "$tag" -f manifest_sha256="$(sha256sum SHA256SUMS | cut -d' ' -f1)"
```

6. Wait for the signing run. It reconstructs the manifest, compares it with
   the operator's digest, attests the final archives and signs the manifest.
   Download the draft again into an empty directory, inspect its asset list,
   verify it as below and compare the manifest with the local copy. Add the
   release notes and publish with `gh release edit "$tag" --draft=false`.

## Verify a download

Download the archive, `SHA256SUMS` and `SHA256SUMS.sigstore.json` from the same
release. Set the tag and archive name to the ones you downloaded.

```bash
set -euo pipefail
tag=v0.2.5
file="obop-$tag-x86_64-unknown-linux-gnu.tar.gz"
identity="https://github.com/SpaceCorps/obop/.github/workflows/release.yml@refs/tags/$tag"
cosign verify-blob --bundle SHA256SUMS.sigstore.json --certificate-identity "$identity" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com SHA256SUMS
sha256sum "$file" | grep -Fx -f - SHA256SUMS
gh attestation verify "$file" -R SpaceCorps/obop --cert-identity "$identity"
```

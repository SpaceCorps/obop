#!/usr/bin/env python3
"""Read-only, fail-closed operator gate for an explicitly selected OBOP instance.

No Sliplane update/deploy command, no credentials, no automatic upgrade. The
persistent local lease covers the owner's separate, manual deployment action.
"""
import argparse
import hashlib
import json
import os
import re
import stat
import subprocess
import tempfile
import uuid
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

REPO = "SpaceCorps/obop"
IMAGE = "ghcr.io/spacecorps/obop"
ISSUER = "https://token.actions.githubusercontent.com"
TAG = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", re.ASCII)
COMMIT = re.compile(r"[a-f0-9]{40}", re.ASCII)
HASH = re.compile(r"[a-f0-9]{64}", re.ASCII)
DIGEST = re.compile(r"sha256:[a-f0-9]{64}", re.ASCII)
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", re.ASCII)


class Refused(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Refused(message)


def decode(text):
    def unique(pairs):
        data = {}
        for k, v in pairs:
            require(k not in data, "duplicate JSON key")
            data[k] = v
        return data
    try:
        return json.loads(text, object_pairs_hook=unique)
    except (ValueError, TypeError) as exc:
        raise Refused("invalid JSON from evidence source") from exc


def linked(path):
    return path.is_symlink() or bool(getattr(path.lstat(), "st_file_attributes", 0) &
                                     getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0))


def file_hash(path):
    require(path.is_file() and not linked(path) and path.stat().st_size > 0,
            "missing, empty or linked evidence file")
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def valid_tag(tag):
    return isinstance(tag, str) and len(tag) <= 64 and TAG.fullmatch(tag) is not None


def immutable_image(ref):
    require(isinstance(ref, str) and ref.startswith(IMAGE + "@") and
            DIGEST.fullmatch(ref.split("@", 1)[1]),
            "candidate must be the official repository at an immutable sha256 digest")
    return ref.split("@", 1)[1]


def archive_names(tag):
    return {f"obop-{tag}-{arch}-{target}" for arch in ("aarch64", "x86_64")
            for target in ("apple-darwin.tar.gz", "pc-windows-msvc.zip", "unknown-linux-gnu.tar.gz")} | {
                f"obop-{package}-{tag[1:]}.tgz" for package in ("trip-core", "ui-native")}


def checked_release(release, tag):
    require(valid_tag(tag), "expected a stable vMAJOR.MINOR.PATCH tag")
    require(type(release) is dict and release.get("tag_name") == tag and
            release.get("draft") is False and release.get("prerelease") is False and
            isinstance(release.get("published_at"), str) and bool(release["published_at"]),
            "candidate is not GitHub's Latest published stable release")
    assets = {}
    for asset in release.get("assets", []):
        name = asset.get("name")
        require(isinstance(name, str) and name not in assets, "invalid or duplicate release asset")
        assets[name] = asset
    for name in archive_names(tag) | {"SHA256SUMS", "SHA256SUMS.sigstore.json"}:
        asset = assets.get(name, {})
        require(asset.get("state") == "uploaded" and type(asset.get("size")) is int and
                asset["size"] > 0 and DIGEST.fullmatch(asset.get("digest") or ""),
                "release asset/digest missing or not uploaded")
    return assets


def signed_checksums(text, assets, tag):
    actual = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([a-f0-9]{64})  ([A-Za-z0-9_.-]+)", line, re.ASCII)
        require(match is not None, "invalid signed checksum line")
        sha, name = match.groups()
        require(name not in actual and name in archive_names(tag), "unexpected or duplicate checksum asset")
        require(assets[name]["digest"] == "sha256:" + sha, "release asset digest differs from signed manifest")
        actual[name] = sha
    require(set(actual) == archive_names(tag), "signed release manifest incomplete")
    return actual


def dereference_tag(api, tag):
    ref = api(f"repos/{REPO}/git/ref/tags/{tag}")
    require(ref.get("ref") == f"refs/tags/{tag}", "tag ref mismatch")
    obj = ref.get("object", {})
    seen = set()
    for _ in range(8):
        sha, kind = obj.get("sha"), obj.get("type")
        require(isinstance(sha, str) and COMMIT.fullmatch(sha) and sha not in seen,
                "invalid/cyclic tag object")
        if kind == "commit":
            return sha
        require(kind == "tag", "release tag does not identify a commit")
        seen.add(sha)
        annotated = api(f"repos/{REPO}/git/tags/{sha}")
        require(annotated.get("sha") == sha, "annotated tag object mismatch")
        obj = annotated.get("object", {})
    raise Refused("tag annotation depth exceeded")


def command(args, *, timeout=120):
    try:
        result = subprocess.run(args, check=True, text=True, capture_output=True,
                                timeout=timeout, encoding="utf-8", errors="strict")
        return result.stdout
    except (OSError, UnicodeError, subprocess.SubprocessError) as exc:
        # Never print raw Sliplane/API output, errors, arguments, or secret environment values.
        raise Refused(f"evidence command failed: {args[0]}") from exc


class Evidence:
    def api(self, path):
        return decode(command(["gh", "api", path]))

    def latest(self):
        return self.api(f"repos/{REPO}/releases/latest")

    def download(self, tag, asset, directory):
        command(["gh", "release", "download", tag, "--repo", REPO,
                 "--pattern", asset, "--dir", str(directory)])

    def verify_manifest(self, directory, tag):
        identity = f"https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{tag}"
        command(["cosign", "verify-blob", "--bundle", str(directory / "SHA256SUMS.sigstore.json"),
                 "--certificate-identity", identity, "--certificate-oidc-issuer", ISSUER,
                 str(directory / "SHA256SUMS")])

    def verify_native(self, path, tag, commit):
        identity = f"https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{tag}"
        command(["gh", "attestation", "verify", str(path), "--repo", REPO,
                 "--cert-identity", identity, "--source-digest", commit,
                 "--source-ref", f"refs/tags/{tag}"])

    def manifest(self, ref):
        return decode(command(["docker", "buildx", "imagetools", "inspect", "--format", "{{json .Manifest}}", ref]))

    def labels(self, ref):
        return decode(command(["docker", "buildx", "imagetools", "inspect", "--format", "{{json .Image.Config.Labels}}", ref]))

    def verify_image(self, ref, commit):
        # The BuildKit provenance alone is not a cryptographically authenticated builder identity.
        # Require the future image workflow's GitHub artifact attestation, tied to the exact main commit.
        identity = f"https://github.com/{REPO}/.github/workflows/image.yml@refs/heads/main"
        command(["gh", "attestation", "verify", "oci://" + ref, "--repo", REPO,
                 "--cert-identity", identity, "--source-digest", commit,
                 "--source-ref", "refs/heads/main"])

    def service(self, account, service):
        # Sliplane JSON can include secret config. Extract only the deployment reference and status;
        # never persist or print the raw response or command errors.
        result = decode(command(["sliplane", "services", "get", "--account", account,
                                 "--service", service, "--json"]))
        return {"ref": result.get("deployment", {}).get("url"), "status": result.get("status")}

    def health(self, url):
        return health(url)


def verify_candidate(evidence, tag, ref):
    digest = immutable_image(ref)
    assets = checked_release(evidence.latest(), tag)
    commit = dereference_tag(evidence.api, tag)
    with tempfile.TemporaryDirectory(prefix="obop-release-evidence-") as temp:
        directory = Path(temp)
        for name in ("SHA256SUMS", "SHA256SUMS.sigstore.json"):
            require(assets[name]["size"] <= 65536, "release verification metadata too large")
            evidence.download(tag, name, directory)
            path = directory / name
            require(path.stat().st_size == assets[name]["size"] and
                    "sha256:" + file_hash(path) == assets[name]["digest"], "metadata digest mismatch")
        evidence.verify_manifest(directory, tag)
        signed = signed_checksums((directory / "SHA256SUMS").read_text(encoding="utf-8"), assets, tag)
        manifest_hash = file_hash(directory / "SHA256SUMS")
        # A verified release archive attestation binds the signed release's tag identity to its source commit.
        native = f"obop-{tag}-x86_64-unknown-linux-gnu.tar.gz"
        require(assets[native]["size"] <= 512 * 1024**2, "release archive outside verification size policy")
        evidence.download(tag, native, directory)
        native_path = directory / native
        require(native_path.stat().st_size == assets[native]["size"] and
                file_hash(native_path) == signed[native], "native release archive checksum mismatch")
        evidence.verify_native(native_path, tag, commit)
    tag_ref = IMAGE + ":" + commit
    require(evidence.manifest(tag_ref).get("digest") == digest and
            evidence.manifest(ref).get("digest") == digest, "candidate digest differs from released commit image")
    labels = evidence.labels(ref)
    require(labels.get("org.opencontainers.image.revision") == commit and
            labels.get("org.opencontainers.image.source") == "https://github.com/" + REPO,
            "candidate OCI source/revision mismatch")
    evidence.verify_image(ref, commit)
    # Detect a newly published release or retagged source during verification.
    after = checked_release(evidence.latest(), tag)
    for name in archive_names(tag) | {"SHA256SUMS", "SHA256SUMS.sigstore.json"}:
        require(all(after[name][field] == assets[name][field] for field in ("digest", "size", "state")),
                "release asset changed during verification")
    require(dereference_tag(evidence.api, tag) == commit and
            evidence.manifest(tag_ref).get("digest") == digest,
            "release/source image changed during verification")
    return {"tag": tag, "commit": commit, "image": ref, "release_manifest_sha256": manifest_hash}


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise Refused("health endpoint redirected")


def health(url):
    parsed = urlsplit(url)
    require(parsed.scheme == "https" and parsed.hostname and not parsed.username and
            not parsed.password and parsed.path in ("", "/") and not parsed.query and not parsed.fragment,
            "health URL must be an HTTPS origin without credentials or path")
    root = url.rstrip("/")
    opener = build_opener(NoRedirect())
    result = []
    for path in ("/healthz", "/readyz", "/api/openapi.json"):
        try:
            with opener.open(Request(root + path, headers={"Cache-Control": "no-cache"}), timeout=20) as response:
                require(response.status == 200, "instance health endpoint failed")
                data = response.read(8 * 1024**2 + 1)
                require(len(data) <= 8 * 1024**2, "health response too large")
                result.append(decode(data))
        except (OSError, ValueError) as exc:
            raise Refused("instance health/version unavailable") from exc
    require(result[0].get("status") == "ok" and result[1].get("status") == "ready",
            "instance not healthy and ready")
    version = result[2].get("info", {}).get("version")
    require(isinstance(version, str) and valid_tag("v" + version), "invalid OpenAPI core version")
    return version


def previous_image(evidence, service, expected_digest):
    ref = service.get("ref")
    require(service.get("status") == "live" and isinstance(ref, str), "instance not live")
    # An existing known-good commit tag can be recorded without pretending it is an immutable registry digest.
    if ref.startswith(IMAGE + "@"):
        immutable_image(ref)
    else:
        require(ref.startswith(IMAGE + ":") and COMMIT.fullmatch(ref[len(IMAGE)+1:]),
                "current service is not pinned to an official commit/digest")
        labels = evidence.labels(ref)
        require(labels.get("org.opencontainers.image.revision") == ref[len(IMAGE)+1:] and
                labels.get("org.opencontainers.image.source") == "https://github.com/" + REPO,
                "current commit tag does not match OCI source labels")
    digest = evidence.manifest(ref).get("digest")
    require(isinstance(expected_digest, str) and DIGEST.fullmatch(expected_digest) and
            digest == expected_digest and ("@" not in ref or immutable_image(ref) == digest),
            "current known-good digest does not match independent approval")
    return {"ref": ref, "digest": digest}


def check_backup(path, digest):
    require(isinstance(digest, str) and HASH.fullmatch(digest) and file_hash(path) == digest,
            "independently verified backup checksum does not match")


def backup_age(created_at):
    try:
        created = datetime.fromisoformat(created_at.replace("Z", "+00:00"))
    except (ValueError, AttributeError) as exc:
        raise Refused("invalid backup timestamp") from exc
    require(created.tzinfo is not None, "backup timestamp must be timezone aware")
    age = datetime.now(timezone.utc) - created
    require(timedelta(0) <= age <= timedelta(hours=24), "backup is not within the approved 24-hour window")


def safe_dir(path):
    path.mkdir(parents=True, exist_ok=True, mode=0o700)
    require(path.is_dir() and not linked(path), "invalid private operator state directory")
    if os.name == "posix":
        require(not stat.S_IMODE(path.stat().st_mode) & 0o077, "operator state must be private (mode 0700)")
    return path


def service_lease(state, account, service):
    require(NAME.fullmatch(account) and NAME.fullmatch(service), "invalid explicit account/service name")
    key = hashlib.sha256((account + "\0" + service).encode()).hexdigest()
    return state / (key + ".lock")


def write_private(path, data):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, sort_keys=True)
        f.write("\n")


def now():
    return datetime.now(timezone.utc).isoformat()


def prepare(evidence, state, account, service, url, tag, ref, previous_digest, backup, backup_sha, backup_created, backup_verified):
    require(backup_verified is True, "independent backup/restore review required")
    backup_age(backup_created)
    safe_dir(state)
    lease = service_lease(state, account, service)
    try:
        lease.mkdir(mode=0o700)
    except FileExistsError as exc:
        raise Refused("a promotion lease already exists for this service") from exc
    try:
        candidate = verify_candidate(evidence, tag, ref)
        previous = previous_image(evidence, evidence.service(account, service), previous_digest)
        require(previous["digest"] != immutable_image(ref), "candidate is already the current verified digest")
        version = evidence.health(url)
        check_backup(backup, backup_sha)
        plan = {"operation": uuid.uuid4().hex, "prepared_at": now(), "account": account,
                "service": service, "health_url": url, "candidate": candidate,
                "previous": {**previous, "version": version},
                "backup": {"path": str(backup.absolute()), "sha256": backup_sha,
                           "created_at": backup_created, "operator_restore_verified": True}}
        write_private(lease / "plan.json", plan)
        return {"operation": plan["operation"], **candidate, "previous_digest": previous["digest"],
                "backup_sha256": backup_sha, "lease": "held; no service mutation"}
    except Exception:
        # Remove only the new empty lease. If evidence writing was interrupted, preserve state for manual review.
        if not any(lease.iterdir()):
            lease.rmdir()
        raise


def finish_step(evidence, state, account, service, operation, mode):
    lease = service_lease(safe_dir(state), account, service)
    require(lease.is_dir() and not linked(lease), "no pending private promotion lease")
    step = lease / "step.lock"
    try:
        step.mkdir(mode=0o700)
    except FileExistsError as exc:
        raise Refused("another verification of this lease is running") from exc
    try:
        plan_file = lease / "plan.json"
        require(plan_file.is_file() and not linked(plan_file) and plan_file.stat().st_size <= 65536,
                "invalid private promotion plan")
        plan = decode(plan_file.read_text(encoding="utf-8"))
        require(plan.get("account") == account and plan.get("service") == service and
                plan.get("operation") == operation and re.fullmatch(r"[a-f0-9]{32}", operation),
                "promotion operation does not match the lease")
        candidate = plan["candidate"]
        check_backup(Path(plan["backup"]["path"]), plan["backup"]["sha256"])
        if mode == "recheck":
            backup_age(plan["backup"]["created_at"])
        if mode != "abort":
            require(verify_candidate(evidence, candidate["tag"], candidate["image"]) == candidate,
                    "verified release evidence changed; do not promote")
        current = evidence.service(account, service)
        version = evidence.health(plan["health_url"])
        if mode in ("recheck", "abort"):
            require(previous_image(evidence, current, plan["previous"]["digest"]) ==
                    {k: plan["previous"][k] for k in ("ref", "digest")} and
                    version == plan["previous"]["version"], "prior service changed; retain the lease")
            if mode == "recheck":
                return {"operation": operation, **candidate, "lease": "held; ready for explicit operator action"}
        else:
            require(current == {"ref": candidate["image"], "status": "live"} and
                    version == candidate["tag"][1:], "pinned configuration, readiness or version mismatch; retain lease")
        # Close only after evidence succeeds, while the inner step lock is still held.
        history = state / ("promotion-" + operation)
        require(not history.exists(), "promotion journal already exists")
        write_private(lease / "outcome.json", {"operation": operation, "mode": mode, "at": now(),
                                              "observed_version": version, "observed_ref": current["ref"]})
        lease.rename(history)
        step = history / "step.lock"
        return {"operation": operation, "result": "verified" if mode == "verify-after" else "aborted",
                "lease": "closed; private journal retained"}
    finally:
        step.rmdir()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="mode", required=True)
    check = commands.add_parser("check", help="verify an official release image without accessing any service")
    for command_parser in (check,):
        command_parser.add_argument("--tag", required=True)
        command_parser.add_argument("--image", required=True)
    prep = commands.add_parser("prepare", help="verify and reserve a local service lease; never deploy")
    for mode in (prep, *(commands.add_parser(s) for s in ("recheck", "verify-after", "abort"))):
        mode.add_argument("--state-dir", type=Path, required=True)
        mode.add_argument("--account", required=True)
        mode.add_argument("--service", required=True)
        if mode is not prep:
            mode.add_argument("--operation", required=True)
    prep.add_argument("--tag", required=True)
    prep.add_argument("--image", required=True)
    prep.add_argument("--url", required=True)
    prep.add_argument("--previous-digest", required=True)
    prep.add_argument("--backup", type=Path, required=True)
    prep.add_argument("--backup-sha256", required=True)
    prep.add_argument("--backup-created-at", required=True, help="UTC/offset timestamp of the independent backup")
    prep.add_argument("--backup-verified", action="store_true", help="operator confirms independent backup and restore review")
    args = parser.parse_args()
    try:
        ev = Evidence()
        if args.mode == "check":
            out = verify_candidate(ev, args.tag, args.image)
        elif args.mode == "prepare":
            out = prepare(ev, args.state_dir, args.account, args.service, args.url, args.tag,
                          args.image, args.previous_digest, args.backup, args.backup_sha256,
                          args.backup_created_at, args.backup_verified)
        else:
            out = finish_step(ev, args.state_dir, args.account, args.service, args.operation, args.mode)
        print(json.dumps(out, indent=2, sort_keys=True))
    except Refused as exc:
        raise SystemExit(f"Stopped: {exc}. No service mutation; retain any existing private lease.")
    except (KeyError, TypeError, OSError, ValueError):
        # Error messages are intentionally sanitized; don't expose private service/API responses or paths.
        raise SystemExit("Release verification refused; no service mutation. If a lease exists, retain it and review the private evidence.")


if __name__ == "__main__":
    main()

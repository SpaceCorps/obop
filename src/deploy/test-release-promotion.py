#!/usr/bin/env python3
"""Synthetic release/registry/operator fixtures; no network or external command runs."""
import copy
import hashlib
import importlib.util
import json
from datetime import datetime, timedelta, timezone
from pathlib import Path
import tempfile
import sys
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location("guard", Path(__file__).with_name("verify-release-promotion.py"))
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)
TAG = "v0.2.7"
COMMIT = "a" * 40
DIGEST = "sha256:" + "b" * 64
REF = g.IMAGE + "@" + DIGEST
OLD_COMMIT = "c" * 40
OLD_DIGEST = "sha256:" + "d" * 64
OLD_REF = g.IMAGE + ":" + OLD_COMMIT


class FakeEvidence:
    def __init__(self):
        self.files = {name: ("synthetic " + name).encode() for name in g.archive_names(TAG)}
        self.files["SHA256SUMS"] = "\n".join(
            f"{hashlib.sha256(body).hexdigest()}  {name}" for name, body in sorted(self.files.items())
        ).encode() + b"\n"
        self.files["SHA256SUMS.sigstore.json"] = b"synthetic fixture only"
        self.release = {"tag_name": TAG, "draft": False, "prerelease": False,
                        "published_at": "2026-01-01T00:00:00Z", "assets": [
                            {"name": name, "state": "uploaded", "size": len(body),
                             "digest": "sha256:" + hashlib.sha256(body).hexdigest()}
                            for name, body in self.files.items()]}
        self.tag_object = {"type": "commit", "sha": COMMIT}
        self.annotated = {}
        self.tag_digest = DIGEST
        self.candidate_digest = DIGEST
        self.label_commit = COMMIT
        self.source = "https://github.com/" + g.REPO
        self.reject_signature = False
        self.reject_native = False
        self.reject_image_signature = False
        self.calls = []
        self.current = {"ref": OLD_REF, "status": "live"}
        self.version = "0.2.6"

    def latest(self):
        self.calls.append("latest")
        return copy.deepcopy(self.release)

    def api(self, path):
        if path.endswith("git/ref/tags/" + TAG):
            return {"ref": "refs/tags/" + TAG, "object": self.tag_object}
        sha = path.rsplit("/", 1)[1]
        return {"sha": sha, "object": self.annotated[sha]}

    def download(self, tag, name, directory):
        assert tag == TAG
        (directory / name).write_bytes(self.files[name])

    def verify_manifest(self, directory, tag):
        assert tag == TAG and (directory / "SHA256SUMS").is_file()
        self.calls.append("cosign")
        if self.reject_signature:
            raise g.Refused("bad signature")

    def verify_native(self, path, tag, commit):
        assert tag == TAG and commit == COMMIT and path.is_file()
        self.calls.append("native-attestation")
        if self.reject_native:
            raise g.Refused("bad native attestation")

    def manifest(self, ref):
        if ref == OLD_REF or ref == g.IMAGE + "@" + OLD_DIGEST:
            return {"digest": OLD_DIGEST}
        return {"digest": self.tag_digest if ref == g.IMAGE + ":" + COMMIT else self.candidate_digest}

    def labels(self, ref):
        return {"org.opencontainers.image.revision": OLD_COMMIT if ref == OLD_REF else self.label_commit,
                "org.opencontainers.image.source": self.source}

    def verify_image(self, ref, commit):
        assert ref == REF and commit == COMMIT
        self.calls.append("image-attestation")
        if self.reject_image_signature:
            raise g.Refused("no signed image attestation")

    def service(self, account, service):
        assert (account, service) == ("fixture-account", "fixture-instance")
        return dict(self.current)

    def health(self, url):
        assert url == "https://fixture.invalid"
        return self.version


class ReleaseGuard(unittest.TestCase):
    def setUp(self):
        self.ev = FakeEvidence()

    def verify(self):
        return g.verify_candidate(self.ev, TAG, REF)

    def rejects(self):
        with self.assertRaises(g.Refused):
            self.verify()

    def test_published_release_and_two_attestation_chains(self):
        out = self.verify()
        self.assertEqual((out["tag"], out["commit"], out["image"]), (TAG, COMMIT, REF))
        self.assertIn("cosign", self.ev.calls)
        self.assertIn("native-attestation", self.ev.calls)
        self.assertIn("image-attestation", self.ev.calls)
        self.assertEqual(out["release_manifest_sha256"], hashlib.sha256(self.ev.files["SHA256SUMS"]).hexdigest())

    def test_draft_prerelease_unpublished_latest_mismatch(self):
        for field, value in (("draft", True), ("prerelease", True), ("published_at", None),
                             ("tag_name", "v0.2.8")):
            with self.subTest(field=field):
                self.ev = FakeEvidence()
                self.ev.release[field] = value
                self.rejects()

    def test_annotated_tag_and_repeated_object(self):
        sha = "e" * 40
        self.ev.tag_object = {"type": "tag", "sha": sha}
        self.ev.annotated[sha] = {"type": "commit", "sha": COMMIT}
        self.assertEqual(self.verify()["commit"], COMMIT)
        self.ev.annotated[sha] = {"type": "tag", "sha": sha}
        self.rejects()

    def test_mutable_or_foreign_candidate_forbidden(self):
        for ref in (g.IMAGE + ":main", g.IMAGE + ":" + COMMIT, "docker.io/other/obop@" + DIGEST):
            with self.subTest(ref=ref), self.assertRaises(g.Refused):
                g.verify_candidate(self.ev, TAG, ref)

    def test_commit_tag_digest_mismatch(self):
        self.ev.tag_digest = OLD_DIGEST
        self.rejects()

    def test_candidate_digest_mismatch(self):
        self.ev.candidate_digest = OLD_DIGEST
        self.rejects()

    def test_candidate_oci_labels_must_match_source_revision(self):
        self.ev.label_commit = OLD_COMMIT
        self.rejects()
        self.ev.label_commit = COMMIT
        self.ev.source = "https://github.com/other/obop"
        self.rejects()

    def test_signed_manifest_and_native_image_attestations_mandatory(self):
        for field in ("reject_signature", "reject_native", "reject_image_signature"):
            with self.subTest(field=field):
                self.ev = FakeEvidence()
                setattr(self.ev, field, True)
                self.rejects()

    def test_manifest_digest_tampered(self):
        self.ev.files["SHA256SUMS"] += b"changed"
        self.rejects()

    def test_signed_manifest_vs_release_metadata_mismatch(self):
        native = f"obop-{TAG}-x86_64-unknown-linux-gnu.tar.gz"
        for asset in self.ev.release["assets"]:
            if asset["name"] == native:
                asset["digest"] = "sha256:" + "f" * 64
        self.rejects()

    def test_asset_replacement_mid_check_rejected(self):
        latest = self.ev.latest
        def changed():
            out = latest()
            if self.ev.calls.count("latest") > 1:
                out["assets"][0]["size"] += 1
            return out
        self.ev.latest = changed
        self.rejects()

    def test_native_download_tamper_rejected(self):
        native = f"obop-{TAG}-x86_64-unknown-linux-gnu.tar.gz"
        self.ev.files[native] += b"changed"
        self.rejects()

    def test_actual_image_command_pins_workflow_and_source(self):
        with patch.object(g, "command", return_value="") as call:
            g.Evidence().verify_image(REF, COMMIT)
        args = call.call_args.args[0]
        self.assertEqual(args[:4], ["gh", "attestation", "verify", "oci://" + REF])
        self.assertEqual(args[args.index("--source-digest") + 1], COMMIT)
        self.assertEqual(args[args.index("--source-ref") + 1], "refs/heads/main")
        self.assertTrue(args[args.index("--cert-identity") + 1].endswith("/image.yml@refs/heads/main"))

    def test_service_projection_ignores_secret_fields(self):
        with patch.object(g, "command", return_value=json.dumps({
                "deployment": {"url": OLD_REF}, "status": "live", "env": "never output", "deployHookUrl": "fixture"})) as call:
            out = g.Evidence().service("fixture-account", "fixture-instance")
        self.assertEqual(out, {"ref": OLD_REF, "status": "live"})
        self.assertEqual(call.call_args.args[0][:3], ["sliplane", "services", "get"])


class LeaseGuard(unittest.TestCase):
    def setUp(self):
        self.ev = FakeEvidence()
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.state = self.root / "state"
        self.backup = self.root / "backup.fixture"
        self.backup.write_bytes(b"not a real database backup")
        self.backup_sha = g.file_hash(self.backup)
        self.account, self.service, self.url = "fixture-account", "fixture-instance", "https://fixture.invalid"
        self.created = (datetime.now(timezone.utc) - timedelta(minutes=5)).isoformat()

    def tearDown(self):
        self.temp.cleanup()

    def prepare(self):
        return g.prepare(self.ev, self.state, self.account, self.service, self.url, TAG, REF,
                         OLD_DIGEST, self.backup, self.backup_sha, self.created, True)

    def step(self, op, mode):
        return g.finish_step(self.ev, self.state, self.account, self.service, op, mode)

    def lease(self):
        return g.service_lease(self.state, self.account, self.service)

    def test_persistent_lease_prior_backup_recheck_verify_and_journal(self):
        out = self.prepare()
        op = out["operation"]
        with self.assertRaises(g.Refused):
            self.prepare()
        self.assertEqual(self.step(op, "recheck")["image"], REF)
        self.ev.current = {"ref": REF, "status": "live"}
        self.ev.version = TAG[1:]
        self.assertEqual(self.step(op, "verify-after")["result"], "verified")
        self.assertFalse(self.lease().exists())
        journal = self.state / ("promotion-" + op)
        plan = json.loads((journal / "plan.json").read_text())
        self.assertEqual(plan["previous"]["digest"], OLD_DIGEST)
        self.assertEqual(plan["backup"]["sha256"], self.backup_sha)
        self.assertTrue((journal / "outcome.json").is_file())

    def test_mismatch_health_keeps_lease_and_no_rollback(self):
        op = self.prepare()["operation"]
        self.ev.current = {"ref": REF, "status": "live"}
        with self.assertRaises(g.Refused):
            self.step(op, "verify-after")
        self.assertTrue(self.lease().exists())
        self.assertEqual(self.ev.current["ref"], REF)
        self.assertFalse((self.lease() / "outcome.json").exists())

    def test_post_deploy_mutable_tag_not_accepted(self):
        op = self.prepare()["operation"]
        self.ev.current = {"ref": g.IMAGE + ":" + COMMIT, "status": "live"}
        self.ev.version = TAG[1:]
        with self.assertRaises(g.Refused):
            self.step(op, "verify-after")
        self.assertTrue(self.lease().exists())

    def test_latest_change_before_operator_action(self):
        op = self.prepare()["operation"]
        self.ev.release["tag_name"] = "v0.2.8"
        with self.assertRaises(g.Refused):
            self.step(op, "recheck")
        self.assertTrue(self.lease().exists())

    def test_backup_bad_hash_and_old_timestamp_refused(self):
        original = self.backup_sha
        self.backup_sha = "f" * 64
        with self.assertRaises(g.Refused):
            self.prepare()
        self.assertFalse(self.lease().exists())
        self.backup_sha = original
        self.created = (datetime.now(timezone.utc) - timedelta(days=2)).isoformat()
        with self.assertRaises(g.Refused):
            self.prepare()

    def test_backup_changed_after_prepare(self):
        op = self.prepare()["operation"]
        self.backup.write_bytes(b"changed")
        with self.assertRaises(g.Refused):
            self.step(op, "recheck")
        self.assertTrue(self.lease().exists())

    def test_abort_only_on_unchanged_healthy_prior(self):
        op = self.prepare()["operation"]
        self.ev.current = {"ref": REF, "status": "live"}
        with self.assertRaises(g.Refused):
            self.step(op, "abort")
        self.ev.current = {"ref": OLD_REF, "status": "live"}
        self.assertEqual(self.step(op, "abort")["result"], "aborted")

    def test_wrong_operation_and_concurrent_step(self):
        op = self.prepare()["operation"]
        with self.assertRaises(g.Refused):
            self.step("0" * 32, "recheck")
        (self.lease() / "step.lock").mkdir()
        with self.assertRaises(g.Refused):
            self.step(op, "recheck")


if __name__ == "__main__":
    unittest.main(verbosity=2)

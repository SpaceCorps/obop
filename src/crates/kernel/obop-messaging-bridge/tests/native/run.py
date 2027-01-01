#!/usr/bin/env python3
"""Run the synthetic native connector fixture against the exact built OBOP binary."""

import argparse
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.request

PROVIDERS = ("discord", "telegram", "whatsapp", "instagram")
PW = "OBOP-test-only-LongPass-2026"
SRC = Path(__file__).resolve().parents[5]


def run(binary, expected):
    with tempfile.TemporaryDirectory(prefix="obop-native-connectors-") as temporary:
        work = Path(temporary)
        # Never inherit real instance configuration, API keys, proxy settings or credentials.
        env = {k: os.environ[k] for k in ("PATH", "SYSTEMROOT", "WINDIR", "COMSPEC") if k in os.environ}
        env.update({
            "HOME": temporary, "USERPROFILE": temporary, "TMP": temporary, "TEMP": temporary,
            "TMPDIR": temporary, "OBOP_SECRET_KEY": "synthetic-obop-test-key-please-never-use-in-production-2026",
            "OBOP_CONNECTORS_ALLOW_LOOPBACK": "1", "OBOP_FIXTURE_CLI": str(binary),
            "OBOP_FIXTURE_OBSERVABILITY": "true", "OBOP_FIXTURE_HANDOFF": "true",
            "OBOP_FIXTURE_PUBLIC_ROUTE": "true", "NO_PROXY": "127.0.0.1,localhost",
        })
        def cli(phase, args, stdin=None):
            result = subprocess.run([str(binary), *args], cwd=work, env=env,
                                    input=stdin, text=True, capture_output=True, timeout=60)
            if result.returncode:
                raise RuntimeError(f"{phase}: native CLI failed ({result.returncode})")
            return result.stdout
        version = cli("version check", ["--version"]).strip()
        if not version.startswith(f"obop {expected} ("):
            raise RuntimeError("Wrong native core version; refusing fixture")
        for provider in PROVIDERS:
            manifest = str(SRC / "packages" / f"{provider}_connector.toml")
            cli(f"standalone {provider} install", ["modules", "install", manifest, "--db", f"sqlite://{provider}.db"])
            cli(f"combined {provider} install", ["modules", "install", manifest, "--db", "sqlite://extensions.db"])
        print("Four independent and combined compatible-core native installs passed", flush=True)
        groups = ["platform.admin", "base.user", "connectors.admin", "connectors.user",
                  "discord_connector.publisher", "telegram_connector.publisher", "observability.user", "observability.manager"]
        groups.extend(f"{p}_connector.{role}" for p in PROVIDERS
                      for role in ("reader", "manager", "operator", "ingest", "receipt_publisher"))
        for account, allowed in (("fixture-admin", groups), ("fixture-reader", [f"{p}_connector.reader" for p in PROVIDERS])):
            cli(f"create {account}", ["admin", "create", account, "--groups", ",".join(allowed), "--db", "sqlite://extensions.db"], PW + "\n")
        # Reserve a port immediately before launching the server. If another listener wins
        # the narrow bind race, serve exits and readiness refuses; no existing instance is used.
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        env.update({"OBOP_PUBLIC_URL": f"http://127.0.0.1:{port}", "OBOP_FIXTURE_PORT": str(port)})
        with (work / "server.log").open("wb") as log:
            server = subprocess.Popen([str(binary), "serve", "--addr", f"127.0.0.1:{port}", "--db", "sqlite://extensions.db"],
                                      cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
            try:
                opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                deadline = time.monotonic() + 40
                while time.monotonic() < deadline:
                    if server.poll() is not None:
                        raise RuntimeError("Native fixture server exited")
                    try:
                        with opener.open(f"http://127.0.0.1:{port}/healthz", timeout=1) as response:
                            if response.status == 200 and server.poll() is None:
                                break
                    except (OSError, urllib.error.URLError):
                        pass
                    time.sleep(0.25)
                else:
                    raise RuntimeError("Native fixture server readiness timed out")
                result = subprocess.run([sys.executable, str(Path(__file__).with_name("fixture.py"))],
                                        cwd=work, env=env, capture_output=True, text=True, timeout=180)
                if result.returncode:
                    # No raw response, credentials, auth tokens, server log or traceback reaches CI.
                    raise RuntimeError(f"Native synthetic connector fixture failed ({result.returncode})")
                print("Native signed ingress/egress, denied replay, ACL, explicit Helpdesk/CRM handoff and aggregate Observability passed", flush=True)
            finally:
                if server.poll() is None:
                    server.terminate()
                    try:
                        server.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--expected-version", default=tomllib.loads((SRC / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"])
    args = parser.parse_args()
    run(args.binary.resolve(strict=True), args.expected_version)


if __name__ == "__main__":
    main()

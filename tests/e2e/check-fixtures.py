#!/usr/bin/env python3
"""Explicit fixture modes; optional real bind-mount check as Mosquitto's UID.

--lib accepts a pre-fix lib.py for red proof. Setup uses test doubles, while
--live runs the actual pinned broker's config parser in a rootless container.
No credential values, generated certificates or keys are printed.
"""
import argparse
import importlib.util
import os
from pathlib import Path
import stat
import tempfile
from types import SimpleNamespace
from unittest.mock import patch
import uuid

from lib import DEFAULT_BROKER_IMAGE, command


def mode(path, expected):
    actual = stat.S_IMODE(path.stat().st_mode)
    assert actual == expected, f"{path.name}: mode {actual:04o}, expected {expected:04o}"


def setup(lib, directory, binary, auth):
    stack = lib.Stack(directory, "fake-engine", binary, "fake-image", "fake-broker")

    def engine(argv, **kwargs):
        # Only password generation is mocked here. Match its existing explicit
        # readable hash-file mode; never manufacture a plaintext credential.
        assert argv[1] in ("run", "rm")
        if argv[1] == "run":
            assert "mosquitto_passwd" in argv
            (directory / "passwords").touch(mode=0o600)
        return SimpleNamespace(returncode=0)

    with patch.object(lib, "command", side_effect=engine), \
            patch.object(stack, "add_container"), \
            patch.object(stack, "start_app"), \
            patch.object(stack, "wait_subscriptions"), \
            patch.object(stack, "http", return_value=(200, "")), \
            patch.object(lib, "wait_for"):
        stack.setup(1, [], auth=auth)
    return stack


def live(config, image):
    engine = os.environ.get("CONTAINER_ENGINE", "podman")
    name = "mqttx-fixture-" + uuid.uuid4().hex[:10]
    try:
        result = command([engine, "run", "--name", name, "--network", "host",
                          "--user", "1883:1883", "--entrypoint", "mosquitto",
                          "-v", f"{config}:/mosquitto/config/mosquitto.conf:ro,z",
                          image, "-c", "/mosquitto/config/mosquitto.conf",
                          "--test-config"], check=False)
        assert result.returncode == 0, (
            f"uid 1883 config check rc={result.returncode}: "
            f"{result.stdout}{result.stderr}")
        print("fixture bind mount: PASS (uid 1883; real broker config parser)")
    finally:
        command([engine, "rm", "-f", "-v", name], check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lib", type=Path, default=Path(__file__).with_name("lib.py"))
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("fixture_candidate", args.lib)
    lib = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lib)
    previous = os.umask(0o077)
    try:
        with tempfile.TemporaryDirectory(prefix="mqttx-fixture-") as temporary:
            root = Path(temporary)
            if args.live:
                stack = setup(lib, root / "live", "fake-binary", False)
                live(stack.directory / "B1.conf", os.environ.get(
                    "MQTTX_MOSQUITTO_IMAGE", DEFAULT_BROKER_IMAGE))
                return
            for mask in (0o077, 0o002, 0o000):
                os.umask(mask)
                for binary in ("fake-binary", None):
                    for auth in (False, True):
                        directory = root / f"{mask}-{bool(binary)}-{auth}"
                        stack = setup(lib, directory, binary, auth)
                        mode(directory, 0o755)
                        mode(directory / "B1.conf", 0o644)
                        mode(directory / "rules.yaml", 0o644)
                        mode(directory / "brokers.yaml", 0o600)
                        # The mapped test app and host binary share the host owner.
                        assert (directory / "brokers.yaml").stat().st_uid == os.getuid()
                        if auth:
                            mode(directory / "passwords", 0o644)
                            assert stack.password not in (directory / "B1.conf").read_text()
                            assert stack.password not in (directory / "rules.yaml").read_text()
                        # Reloads must not reintroduce ambient modes, even when
                        # starting from an older permissive brokers.yaml fixture.
                        import fixtures
                        (directory / "brokers.yaml").chmod(0o666)
                        fixtures.write_brokers(stack, {"brokers": []})
                        mode(directory / "brokers.yaml", 0o600)
                print(f"fixture modes: PASS (umask {mask:03o}; host/image; anonymous/auth; rewrites)")
            print("fixture credentials: PASS (brokers.yaml 0600; hash fixture unchanged; no values printed)")
            # Keep UID and resource ownership regressions in the canonical gate.
            from check_identity import contracts as identity_contracts
            identity_contracts(Path(__file__).parent)
            from check_volumes import contracts
            contracts(Path(__file__).parent)
    finally:
        os.umask(previous)


if __name__ == "__main__":
    main()

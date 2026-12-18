#!/usr/bin/env python3
"""UID contracts at real launch sites; engine doubles never print credentials."""
import argparse
from contextlib import ExitStack
import importlib.util
from pathlib import Path
import stat
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def contracts(source):
    lib = load(source / "lib.py", "identity_candidate")
    with patch.dict(sys.modules, {"lib": lib}):
        fixtures = load(source / "fixtures.py", "identity_fixtures")
    for engine in ("docker", "podman", "/usr/bin/podman"):
        for mask in (0o077, 0o002):
            with tempfile.TemporaryDirectory(prefix="mqttx-identity-") as temporary:
                directory = Path(temporary) / "case"
                stack = lib.Stack(directory, engine, None, "test-app", "test-broker")
                seen = set()

                def command(argv, **kwargs):
                    if argv[1] == "run":
                        if "mosquitto_passwd" in argv:
                            label = "password"
                            (directory / "passwords").touch(mode=0o600)
                        elif "/generate.sh" in argv:
                            label = "TLS"
                        elif "test-app" in argv:
                            label = ("status" if "status" in argv else
                                     "probe" if "--probe" in argv else "service")
                        else:
                            label = "broker/client"
                        seen.add(label)
                        if label == "broker/client":
                            assert "--user" not in argv and "--userns=keep-id" not in argv, (
                                "broker/client identity must remain the image default")
                        else:
                            assert "--user" in argv, f"{label}: missing explicit host UID/GID"
                            podman = Path(engine).name == "podman"
                            writer = label in {"password", "TLS"}
                            default_rootless = podman and writer
                            expected_user = "0:0" if default_rootless else "2001:3001"
                            assert argv[argv.index("--user") + 1] == expected_user, (
                                f"{label}: wrong writer/reader UID/GID mapping")
                            assert ("--userns=host" in argv) == default_rootless, (
                                f"{label}: wrong default rootless writer mapping")
                            assert ("--userns=keep-id" in argv) == (podman and not writer), (
                                f"{label}: wrong private reader mapping")
                        if label == "service":
                            assert "--read-only" in argv, "service rootfs must be read-only"
                            assert argv[argv.index("--cap-drop") + 1] == "ALL"
                            assert argv[argv.index("--security-opt") + 1] == "no-new-privileges"
                    return SimpleNamespace(returncode=0, stdout="{}", stderr="")

                with ExitStack() as context:
                    import os
                    previous = os.umask(mask)
                    context.callback(os.umask, previous)
                    context.enter_context(patch.object(lib.os, "getuid", return_value=2001))
                    context.enter_context(patch.object(lib.os, "getgid", return_value=3001))
                    context.enter_context(patch.object(lib, "command", side_effect=command))
                    context.enter_context(patch.object(lib, "wait_for"))
                    context.enter_context(patch.object(stack, "wait_subscriptions"))
                    context.enter_context(patch.object(stack, "http", return_value=(200, "")))
                    stack.setup(1, [], auth=True)
                    fixtures.tls_material(stack)
                    fixtures.cli(stack, "--probe")
                    stack.cli_status()
                assert seen == {"password", "TLS", "probe", "status", "service", "broker/client"}
                for name, mode in (("brokers.yaml", 0o600), ("passwords", 0o644)):
                    assert stat.S_IMODE((directory / name).stat().st_mode) == mode
                assert not (directory / "runtime").stat().st_mode & 0o007
                print(f"fixture identity: PASS ({engine}; umask {mask:03o}; five mapped sites; "
                      "broker unchanged; private config; read-only service)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=Path(__file__).parent)
    contracts(parser.parse_args().source)

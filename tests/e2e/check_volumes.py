#!/usr/bin/env python3
"""One-shot ownership and whole-run inventory regressions; no prune or credentials."""
import argparse
from contextlib import ExitStack, redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Engine:
    """Explicit engine double: only rm -v releases image-declared volumes."""
    def __init__(self, directory, fault=None):
        self.directory, self.fault = directory, fault
        self.volumes = {"unrelated-cache"}
        self.containers = {}
        self.runs = 0

    def command(self, argv, **kwargs):
        argv = list(map(str, argv))
        stdout = ""
        if argv[1] == "run":
            self.runs += 1
            name = argv[argv.index("--name") + 1] if "--name" in argv else "unnamed"
            volume = f"anonymous-{self.runs}"
            self.volumes.add(volume)
            self.containers[name] = volume
            if "mosquitto_passwd" in argv:
                (self.directory / "passwords").touch()
            if self.fault:
                raise self.fault
            stdout = "--metrics-listen" if "--help" in argv else "{}"
        elif argv[1] == "rm":
            assert "-f" in argv and "-v" in argv, "removal lacks -f -v"
            self.volumes.discard(self.containers.pop(argv[-1]))
        elif argv[1:3] == ["volume", "ls"]:
            stdout = "\n".join(sorted(self.volumes))
        elif argv[1] == "ps":
            stdout = "\n".join(sorted(self.containers))
        return SimpleNamespace(returncode=0, stdout=stdout, stderr="")


def helpers(lib, fixtures, root):
    for label in ("password", "tls", "cli", "status"):
        for failure in (None, subprocess.TimeoutExpired("fixture", 1), KeyboardInterrupt()):
            directory = root / f"{label}-{type(failure).__name__}"
            stack = lib.Stack(directory, "fake-engine", None, "fake-image", "fake-broker", keep=True)
            engine = Engine(directory, failure)
            with ExitStack() as context:
                context.enter_context(patch.object(lib, "command", side_effect=engine.command))
                context.enter_context(patch.object(fixtures, "command", side_effect=engine.command))
                for method in ("add_container", "start_app", "wait_subscriptions"):
                    context.enter_context(patch.object(stack, method))
                context.enter_context(patch.object(stack, "http", return_value=(200, "")))
                context.enter_context(patch.object(lib, "wait_for"))
                try:
                    if label == "password":
                        stack.setup(1, [], auth=True)
                    elif label == "tls":
                        fixtures.tls_material(stack)
                    elif label == "cli":
                        fixtures.cli(stack, "--check")
                    else:
                        stack.cli_status()
                except (subprocess.TimeoutExpired, KeyboardInterrupt) as error:
                    assert error is failure
                else:
                    assert failure is None, "injected failure was swallowed"
            assert engine.runs == 1
            assert engine.volumes == {"unrelated-cache"} and not engine.containers, (
                f"{label}: one-shot leaked anonymous volume/container ({type(failure).__name__})")
    print("fixture helper ownership: PASS (password/TLS/CLI/status; success/timeout/interrupt; keep)")


def inventories(lib, driver, root):
    # Execute the actual driver with one no-op scenario and a fake engine. A
    # prerequisite leak must not become part of the accepted baseline.
    scenarios = root / "scenarios"
    scenarios.mkdir()
    (scenarios / "T1_noop.py").write_text("def run(stack):\n    pass\n")
    for leak in (None, "build", "help", "scenario", "replacement", "build-failure"):
        engine = Engine(root)
        output = io.StringIO()

        def command(argv, **kwargs):
            result = engine.command(argv, **kwargs)
            if (argv[1] == "build" and leak in ("build", "build-failure")) or (
                    argv[1] == "run" and "--help" in argv and leak == "help"):
                engine.volumes.add("leaked-prerequisite")
                if leak == "build-failure":
                    raise AssertionError("injected build failure")
            return result

        def finish(_stack):
            if leak in ("scenario", "replacement"):
                engine.volumes.add("leaked-scenario")
            if leak == "replacement":
                engine.volumes.remove("unrelated-cache")

        with ExitStack() as context:
            context.enter_context(patch.object(driver, "__file__", str(root / "driver.py")))
            context.enter_context(patch.dict(os.environ, {
                "CONTAINER_ENGINE": "fake-engine", "MQTTX_BIN": "",
                "E2E_ARTIFACTS": str(root / f"artifacts-{leak}")}))
            context.enter_context(patch.object(sys, "argv", ["driver.py"]))
            context.enter_context(patch.object(lib, "command", side_effect=command))
            context.enter_context(patch.object(driver, "command", side_effect=command))
            context.enter_context(patch.object(lib.Stack, "finish", finish))
            for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGALRM):
                context.callback(signal.signal, sig, signal.getsignal(sig))
            with redirect_stdout(output):
                try:
                    rc = driver.main()
                except AssertionError as error:
                    assert leak == "build-failure" and str(error) == "injected build failure"
                    rc = 1
        expected = "PASS" if leak is None else "FAIL"
        lines = output.getvalue().splitlines()
        cleanup = [line for line in lines if line.startswith("cleanup:")]
        assert len(cleanup) == 1 and cleanup[0].endswith(expected), (
            f"{leak}: inventory did not report {expected}: {cleanup}")
        assert rc == (0 if leak is None else 1), f"{leak}: wrong driver exit {rc}"
        assert "volumes before=1" in cleanup[0], "prerequisites polluted baseline"
        print(f"fixture inventory {leak or 'clean'}: PASS (driver exit {rc}; {cleanup[0]})")


def contracts(source):
    lib = load(source / "lib.py", "volume_candidate")
    failures = []
    with patch.dict(sys.modules, {"lib": lib}):
        fixtures = load(source / "fixtures.py", "volume_fixtures")
        driver = load(source / "driver.py", "volume_driver")
        for label, check in (("helpers", lambda root: helpers(lib, fixtures, root)),
                             ("inventory", lambda root: inventories(lib, driver, root))):
            with tempfile.TemporaryDirectory(prefix="mqttx-volume-") as temporary:
                try:
                    check(Path(temporary))
                except AssertionError as error:
                    failures.append(f"{label}: {error}")
    assert not failures, "; ".join(failures)


def live():
    import lib
    engine = os.environ.get("CONTAINER_ENGINE", "podman")
    image = os.environ.get("MQTTX_MOSQUITTO_IMAGE", lib.DEFAULT_BROKER_IMAGE)
    before = lib.volume_inventory(engine)
    real_command = lib.command
    observed = set()

    def command(argv, **kwargs):
        try:
            return real_command(argv, **kwargs)
        finally:
            if argv[1] == "run":
                name = argv[argv.index("--name") + 1]
                data = json.loads(real_command([engine, "inspect", name]).stdout)[0]
                volumes = {mount["Name"] for mount in data["Mounts"] if mount["Type"] == "volume"}
                assert volumes, "live fixture has no image-declared volume"
                observed.update(volumes)

    for label, entrypoint, args, timeout in (
            ("success", "true", [], 30), ("nonzero", "false", [], 30),
            ("timeout", "tail", ["-f", "/dev/null"], 2)):
        with patch.object(lib, "command", side_effect=command):
            try:
                result = lib.run_container(engine, "--entrypoint", entrypoint, image, *args,
                                           check=False, timeout=timeout)
            except subprocess.TimeoutExpired:
                assert label == "timeout"
            else:
                assert label != "timeout"
                assert result.returncode == (0 if label == "success" else 1)
        after = lib.volume_inventory(engine)
        assert after == before and not after.intersection(observed), "live one-shot leaked volumes"
        print(f"fixture live {label}: PASS (volumes before={len(before)} after={len(after)})")
    print(f"fixture live anonymous volumes: PASS ({len(observed)} created; 0 remain)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=Path(__file__).parent)
    parser.add_argument("--live", action="store_true")
    options = parser.parse_args()
    contracts(options.source)
    if options.live:
        live()

#!/usr/bin/env python3
"""Startup artifact regression; --live forces a real missing broker config."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

from lib import DEFAULT_BROKER_IMAGE, command, require, volume_inventory


def load(path):
    spec = importlib.util.spec_from_file_location("diagnostic_candidate", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def report(stack):
    path = stack.directory / "B1-startup.log"
    require(path.is_file(), "missing B1-startup.log after broker readiness failure")
    require(stat.S_IMODE(path.stat().st_mode) == 0o600, "startup artifact is not private")
    data = json.loads(path.read_text())
    require(data["engine"] == stack.engine, "engine identity missing")
    require(data["run_argv"][:2] == [stack.engine, "run"], "exact run argv missing")
    require(data["inspect_mounts"]["argv"] == [stack.engine, "inspect", "--format",
            "{{json .Mounts}}", stack.brokers["B1"]], "inspect must be mount-only")
    require(len(data["source_paths"]) == 2, "both bind sources must be listed")
    for source in data["source_paths"]:
        require(source["argv"][:3] == ["ls", "-ldn", "--"], "numeric source listing missing")
    if stack.password:
        require(stack.password not in path.read_text(), "credential exposed in startup artifact")
    return data


def fake_cases(module):
    for case in ("unready", "run-failed", "probe-errors", "ready", "keep"):
        with tempfile.TemporaryDirectory(prefix="mqttx-diagnostic-") as temporary:
            stack = module.Stack(Path(temporary) / "space in path", "fake-engine", "fake-binary",
                                 "fake-app", "fake-broker", keep=case == "keep")
            calls = []

            def fake(argv, **kwargs):
                argv = [str(arg) for arg in argv]
                calls.append(argv)
                if argv[1] == "run" and case == "run-failed":
                    raise AssertionError("forced run failure")
                diagnostic = "--version" in argv or "--format" in argv and "{{json .Mounts}}" in argv
                if diagnostic or argv[0] == "ls":
                    require(kwargs.get("timeout") == 5 and kwargs.get("check") is False,
                            "diagnostic command is not bounded/best-effort")
                if case == "probe-errors":
                    if "--version" in argv:
                        raise subprocess.TimeoutExpired(argv, 5)
                    if diagnostic:
                        return SimpleNamespace(returncode=125, stdout="", stderr="forced inspect failure")
                    if argv[0] == "ls":
                        raise FileNotFoundError("forced missing ls")
                output = ""
                if "--version" in argv:
                    output = "fake-engine version test\n"
                elif argv[1] == "inspect":
                    output = "[]" if "--format" in argv else '[{"Mounts": []}]'
                elif argv[0] == "ls":
                    output = "source metadata\n"
                return SimpleNamespace(returncode=0, stdout=output, stderr="")

            with patch.object(module, "command", side_effect=fake), \
                    patch.object(module, "wait_for", side_effect=None if case == "ready" else AssertionError("forced readiness failure")), \
                    patch.object(stack, "start_app"), \
                    patch.object(stack, "wait_subscriptions"), \
                    patch.object(stack, "http", return_value=(200, "")):
                try:
                    stack.setup(1, [])
                except AssertionError as error:
                    require(case != "ready" and str(error) in ("forced run failure", "forced readiness failure"),
                            f"unexpected setup error: {error}")
                else:
                    require(case == "ready", "forced failure did not fail")
                stack.finish()
            if case == "ready":
                require(not (stack.directory / "B1-startup.log").exists(), "ready broker marked failed")
            else:
                data = report(stack)
                actual_run = next(argv for argv in calls if argv[1] == "run")
                require(data["run_argv"] == actual_run, "run argv changed (including whitespace)")
                inspection = data["inspect_mounts"]["argv"]
                if case != "keep":
                    removal = next(argv for argv in calls if argv[1] == "rm")
                    require(calls.index(inspection) < calls.index(removal), "inspect ran after removal")
                if case == "probe-errors":
                    require(data["engine_version"]["error"] == "TimeoutExpired", "timeout hidden")
                    require(data["inspect_mounts"]["returncode"] == 125, "inspect failure hidden")
                    require(all(p["error"] == "FileNotFoundError" for p in data["source_paths"]), "OS error hidden")
            require(any(argv[1] == "rm" for argv in calls) == (case != "keep"), "cleanup/keep contract changed")
            print(f"broker diagnostics: PASS ({case})", flush=True)


def live(module, artifacts):
    artifacts.mkdir(parents=True, exist_ok=False)
    artifacts.chmod(0o700)
    engine = os.environ.get("CONTAINER_ENGINE", "podman")
    image = os.environ.get("MQTTX_MOSQUITTO_IMAGE", DEFAULT_BROKER_IMAGE)
    before_volumes = volume_inventory(engine)
    before_containers = command([engine, "ps", "-a", "--format", "{{.Names}}"]).stdout.splitlines()
    stack = module.Stack(artifacts / "forced", engine, "unused-binary", "", image)
    missing = stack.directory / "empty-config"
    missing.mkdir(mode=0o755)
    original = stack.add_container
    runs = {}

    def broken_mount(name, *args):
        args = list(args)
        if name in stack.brokers.values():
            args[1] = f"{missing}:/mosquitto/config:ro,z"
        runs[name] = [engine, "run", "-d", "--name", name, "--stop-timeout", "1", "--network", "host", *args]
        return original(name, *args)

    try:
        with patch.object(stack, "add_container", side_effect=broken_mount):
            stack.setup(1, [], auth=True)
    except AssertionError as error:
        require("waiting for B1 MQTT accepts QoS1 publication" in str(error), f"wrong forced failure: {error}")
        (stack.directory / "failure.txt").write_text(str(error) + "\n")
        print(f"broker diagnostics forced failure: {error}", flush=True)
    else:
        raise AssertionError("broken config unexpectedly became ready")
    finally:
        stack.finish()
    require(volume_inventory(engine) == before_volumes, "forced failure leaked volumes")
    require(command([engine, "ps", "-a", "--format", "{{.Names}}"]).stdout.splitlines() == before_containers,
            "forced failure changed container inventory")
    data = report(stack)
    require(data["run_argv"] == runs[stack.brokers["B1"]], "artifact differs from actual run arguments")
    require(data["engine_version"]["returncode"] == 0 and data["engine_version"]["stdout"].strip(), "version unavailable")
    require(data["inspect_mounts"]["returncode"] == 0, "mount inspect failed")
    mounts = json.loads(data["inspect_mounts"]["stdout"])
    require(any(m["Source"] == str(missing) and m["Destination"] == "/mosquitto/config" for m in mounts),
            "engine inspect does not show the broken bind")
    require(all(p["returncode"] == 0 and p["stdout"].strip() for p in data["source_paths"]), "source ls failed")
    logs = (stack.directory / f'{stack.brokers["B1"]}.log').read_text()
    expected = "Error: Unable to open config file '/mosquitto/config/mosquitto.conf'"
    require(expected in logs, "broker failed for an unrelated reason")
    print(data["engine_version"]["stdout"].strip())
    print(expected)
    print("broker diagnostics live: PASS (exact argv; inspected broken bind; source ls; credential exclusion; cleanup)")
    print(f"broker diagnostics artifact: {stack.directory / 'B1-startup.log'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lib", type=Path, default=Path(__file__).with_name("lib.py"))
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--artifacts", type=Path)
    args = parser.parse_args()
    module = load(args.lib)
    if args.live:
        if args.artifacts is None:
            parser.error("--live requires --artifacts (a fresh directory)")
        live(module, args.artifacts.resolve())
    else:
        fake_cases(module)


if __name__ == "__main__":
    main()

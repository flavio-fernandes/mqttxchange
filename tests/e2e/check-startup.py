#!/usr/bin/env python3
"""Deterministic setup barrier regression; test doubles, not MQTT evidence."""
import argparse
import importlib.util
from pathlib import Path
import tempfile
from unittest.mock import patch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lib", type=Path, default=Path(__file__).with_name("lib.py"))
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("harness_lib", args.lib)
    assert spec is not None and spec.loader is not None
    lib = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lib)

    def ack(broker, session):
        return (" INFO subscriptions acknowledged; publish admission enabled "
                f"broker={broker} session={session} suppressed=0\n")

    # B1 has two private ingress sessions; B2 is shared across two rules;
    # B3 is output-only. A repeated B1 acknowledgment must not count twice.
    rules = [{"in": broker, "out": "B3", "topic": topic}
             for broker in ("B1", "B2") for topic in ("a", "b")]
    logs = [ack("B3", "out"), ack("B1", "first") * 2 + ack("B3", "out"),
            ack("B1", "first") + ack("B1", "second"),
            ack("B1", "first") + ack("B1", "second") + ack("B2", "shared")]
    with tempfile.TemporaryDirectory(prefix="mqttx-startup-") as temporary:
        for binary in ("fake-binary", None):
            stack = lib.Stack(Path(temporary) / ("host" if binary else "image"),
                              "fake-engine", binary, "fake-image", "fake-broker")
            seen = []

            def wait(description, condition, timeout=15):
                if description.startswith("bridge subscriptions acknowledged"):
                    assert timeout == 20, "subscription wait must be bounded"
                    for index, text in enumerate(logs):
                        with patch.object(stack, "log", return_value=text):
                            assert bool(condition()) == (index == 3), (description, index)
                    seen.append(description)
                    return True
                assert condition(), description

            with patch.object(stack, "add_container"), \
                    patch.object(stack, "http", return_value=(200, "")), \
                    patch.object(lib, "command") as command, \
                    patch.object(lib.subprocess, "Popen"), \
                    patch.object(lib, "wait_for", side_effect=wait):
                command.return_value.returncode = 0
                stack.setup(3, rules, {"B1": {"unique": True}})
            if stack.process_log:
                stack.process_log.close()
            assert len(seen) == 1, "setup returned without waiting for bridge subscriptions"
            print(f"startup barrier: {'host' if binary else 'image'} PASS; all ingress sessions, no output-only/duplicate credit")

    # Exercise the real bounded waiter rather than allowing a missing ACK to hang.
    try:
        lib.wait_for("bridge subscriptions acknowledged (missing fixture)", lambda: False, timeout=0)
    except AssertionError as error:
        assert "timeout (0s) waiting for bridge subscriptions acknowledged" in str(error)
        print(f"startup barrier: missing ACK fails with diagnostic: {error}")
    else:
        raise AssertionError("missing ACK did not time out")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Discovery, summary, bounded suite lifetime and unconditional ownership cleanup."""
import argparse
import importlib.util
import os
import re
from pathlib import Path
import signal
import sys
import tempfile
import time
import traceback

from lib import DEFAULT_BROKER_IMAGE, Stack, command, require, run_container, volume_inventory
from budgets import PHASE_SECONDS


class SuiteDeadline(KeyboardInterrupt):
    """Escape scenario error handling but still run unconditional cleanup."""


class Budgets:
    """Independent cumulative ordinary-suite and T8b soak wall-time budgets."""
    def __init__(self):
        self.remaining = dict(PHASE_SECONDS)

    def group(self, name):
        return "T8b" if name == "T8b" else "ordinary"

    def allowance(self, name, scenario_elapsed=0.0):
        value = self.remaining[self.group(name)]
        if value <= 0:
            raise SuiteDeadline(self.diagnostic(name, 0, "stack.finish/cleanup", scenario_elapsed))
        return value

    def diagnostic(self, name, elapsed, waiting, scenario_elapsed=None):
        group = self.group(name)
        limit = PHASE_SECONDS[group]
        used = limit - self.remaining[group] + elapsed
        if scenario_elapsed is None:
            scenario_elapsed = elapsed
        return (f"suite watchdog expired: phase={group} elapsed={used:.2f}s "
                f"budget={limit}s scenario={name} scenario_elapsed={scenario_elapsed:.2f}s "
                f"waiting={waiting}; harness deadline, not a scenario assertion failure")

    def charge(self, name, elapsed):
        self.remaining[self.group(name)] -= elapsed


def interrupted(signum, _frame):
    raise KeyboardInterrupt(f"signal {signum}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenario", nargs="*", help="IDs such as T3 (default: all)")
    parser.add_argument("--keep", action="store_true", help="retain stack, even on failure")
    args = parser.parse_args()
    files = sorted(Path(__file__).with_name("scenarios").glob("T[0-9]*.py"),
                   key=lambda p: (int(re.findall(r"^T(\d+)", p.stem)[0]), p.name))
    known = {p.stem.split('_')[0]: p for p in files}
    require(len(known) == len(files), "duplicate scenario IDs")
    require(not set(args.scenario) - known.keys(), "unknown scenario ID")
    selected = [p for key, p in known.items() if not args.scenario or key in args.scenario]
    require(selected, "no scenarios discovered")
    engine = os.environ["CONTAINER_ENGINE"]
    binary = os.environ.get("MQTTX_BIN")
    image = os.environ.get("MQTTX_IMAGE", "localhost/mqttxchange-e2e:local")

    base = Path(os.environ.get("E2E_ARTIFACTS", tempfile.mkdtemp(prefix="mqttx-e2e-"))).resolve()
    base.mkdir(parents=True, exist_ok=True)
    base.chmod(0o700)  # Generated credentials stay private on the host.
    print(f"artifacts: {base}", flush=True)
    results = []
    before_volumes = volume_inventory(engine)
    before_containers = set(command([engine, "ps", "-a", "--filter", "name=mqttx-e2e-",
                                     "--format", "{{.Names}}"]).stdout.splitlines())
    started = time.monotonic()
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    budgets = Budgets()
    try:
        # Inventory covers prerequisites too, including build/help failure paths.
        # Their bounded commands remain outside the scenario time budgets.
        if binary:
            binary = str(Path(binary).resolve(strict=True))
            help_text = command([binary, "--help"]).stdout
        else:
            root = Path(__file__).resolve().parents[2]
            command([engine, "build", "-f", str(root / "tests/e2e/Containerfile"),
                     "-t", image, str(root)], timeout=600, visible=True)
            help_text = run_container(engine, image, "--help").stdout
        require("--metrics-listen" in help_text,
                "binary lacks http-metrics; build with cargo build --locked --features http-metrics")
        broker_image = os.environ.get("MQTTX_MOSQUITTO_IMAGE", DEFAULT_BROKER_IMAGE)
        if command([engine, "image", "inspect", broker_image], check=False).returncode:
            command([engine, "pull", broker_image], timeout=180, visible=True)
        started = time.monotonic()
        for path in selected:
            name = path.stem.split('_')[0]
            stack = Stack(base / name, engine, binary, image, broker_image, args.keep)
            begin = time.monotonic()
            result = "FAIL"

            def deadline(_signum, frame):
                waiting = f"{Path(frame.f_code.co_filename).name}:{frame.f_code.co_name}:{frame.f_lineno}"
                raise SuiteDeadline(budgets.diagnostic(name, time.monotonic() - begin, waiting))

            try:
                signal.signal(signal.SIGALRM, deadline)
                signal.setitimer(signal.ITIMER_REAL, budgets.allowance(name))
                spec = importlib.util.spec_from_file_location(name, path)
                assert spec is not None and spec.loader is not None
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                outcome = module.run(stack)
                stack.check_monitor()
                require(outcome in (None, "SKIP"), "invalid scenario outcome")
                result = outcome or "PASS"
            except SuiteDeadline as error:
                result = "DEADLINE"
                (stack.directory / "failure.txt").write_text(f"{error}\n")
                raise
            except Exception as error:
                print(f"{name}: FAIL: {error}", flush=True)
                (stack.directory / "failure.txt").write_text(traceback.format_exc())
            finally:
                # An interrupt during cleanup must not strand the remaining stack.
                # Every cleanup operation already has its own short deadline.
                signal.setitimer(signal.ITIMER_REAL, 0)
                signal.signal(signal.SIGINT, signal.SIG_IGN)
                signal.signal(signal.SIGTERM, signal.SIG_IGN)
                try:
                    stack.finish()
                except Exception as error:
                    result = "FAIL" if result != "DEADLINE" else result
                    print(f"{name}: cleanup/collection FAIL: {error}", flush=True)
                elapsed = time.monotonic() - begin
                budgets.charge(name, elapsed)
                if budgets.remaining[budgets.group(name)] <= 0:
                    result = "DEADLINE"
                    diagnostic = budgets.diagnostic(name, 0, "stack.finish/cleanup", elapsed)
                    with (stack.directory / "failure.txt").open("a") as output:
                        output.write(f"after cleanup: {diagnostic}\n")
                results.append((name, result, elapsed))
                signal.signal(signal.SIGINT, interrupted)
                signal.signal(signal.SIGTERM, interrupted)
            # Cleanup is uninterruptible but charged to the same budget. A final
            # scenario that overruns during cleanup must not silently pass.
            budgets.allowance(name, elapsed)
    except SuiteDeadline as error:
        print(f"e2e deadline: {error}", flush=True)
        return 124
    except KeyboardInterrupt as error:
        print(f"e2e interrupted: {error}", flush=True)
        return 130
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        if not args.keep:
            after_volumes = volume_inventory(engine)
            after_containers = set(command([engine, "ps", "-a", "--filter", "name=mqttx-e2e-",
                                            "--format", "{{.Names}}"]).stdout.splitlines())
            clean = after_volumes == before_volumes and after_containers == before_containers
            print(f"cleanup: containers before={len(before_containers)} after={len(after_containers)}; "
                  f"volumes before={len(before_volumes)} after={len(after_volumes)}; "
                  f"{'PASS' if clean else 'FAIL'}", flush=True)
            if not clean:
                results.append(("cleanup", "FAIL", 0))
        print("\nSCENARIO  RESULT  SECONDS")
        for name, result, elapsed in results:
            print(f"{name:8}  {result:6}  {elapsed:.2f}")
        print(f"suite seconds: {time.monotonic() - started:.2f}", flush=True)
        print("budget seconds: " + "; ".join(
            f"{group}={limit - budgets.remaining[group]:.2f}/{limit}"
            for group, limit in PHASE_SECONDS.items()), flush=True)
    return int(any(result not in ("PASS", "SKIP") for _, result, _ in results))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        print(f"e2e: {exc}", file=sys.stderr)
        sys.exit(1)

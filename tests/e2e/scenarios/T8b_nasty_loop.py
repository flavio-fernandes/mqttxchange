"""Six isolated 60s runs; overlap windows, never shorten or retry them.

Derived from check-loop-seed.py. One seed is circulation, not amplification.
Saturation adds 64 QoS1 inputs per broker per sampling round (at most one round
per second), far beyond the 20-token burst + 3 queue slots. Counter checkpoints,
not the intended input rate, prove that this workload actually causes shedding.
Growing topics add 4096 bytes EVERY hop: exactly 15 publishes then one refusal
at the protocol's 65535-byte guard, even with --allow-loops.
"""
import json
import os
from pathlib import Path
import re
import socket
import threading
import time

from lib import command, loop_warnings, require, wait_for

WINDOW = 60
TOPIC = "loop/seed"
# A legal prefix ends on a level boundary; keep its total growth at 4096 bytes.
PREFIX = "x" * 4095 + "/"


def resources(pid):
    # /proc stat fields after comm: utime=14, stime=15, rss=24.
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return ((int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK"),
            int(fields[21]) * os.sysconf("SC_PAGE_SIZE"))


def socket_status(stack):
    start = time.monotonic()
    deadline = start + 2
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(2)
        sock.connect(str(stack.directory / "runtime/status.sock"))
        sock.sendall(b"status\n")
        data = bytearray()
        while True:
            remaining = deadline - time.monotonic()
            require(remaining > 0, "status exceeded 2s operational deadline")
            sock.settimeout(remaining)
            part = sock.recv(65536)
            if not part:
                break
            data.extend(part)
            require(len(data) <= 8 * 1024 * 1024, "oversized status response")
    report = json.loads(data)
    # Raw `status` returns Report, not the CLI renderer's `source` decoration.
    # This request reads only the live socket: there is no file fallback here.
    require(report["schema"] == 1 and report["complete"], "incomplete socket report")
    return report, time.monotonic() - start


def inspect_app(stack):
    return json.loads(stack.engine_command("inspect", stack.app_container).stdout)[0]["State"]


class Case:
    def __init__(self, stack, phase, retained):
        self.stack, self.phase, self.retained = stack, phase, retained
        rules = [{"in": "B1", "out": "B2", "topic": "#"},
                 {"in": "B2", "out": "B1", "topic": "#"}]
        if phase == "growing":
            for rule in rules:
                rule["topic_prefix"] = PREFIX
        policies = {b: {"throttle": "20/1s", "queue": 3} for b in ("B1", "B2")}
        stack.setup(2, rules, policies, extra_args=("--allow-loops",))
        self.pid = stack.process.pid if stack.binary else inspect_app(stack)["Pid"]
        self.baseline_cpu, self.baseline_rss = resources(self.pid)
        self.samples = []
        self.injected = 0
        self.next_burst = 0
        self.started = None
        self.done = False

    def publish(self, broker, count):
        command(self.stack.client_command("mosquitto_pub", broker) +
                ["-V", "mqttv5", "-q", "1", "-t", TOPIC, "-l"] +
                (["-r"] if self.retained else []),
                input="one-seed\n" * count, timeout=5)
        self.injected += count

    def start(self):
        self.started = time.monotonic()
        if self.phase != "saturation":
            self.publish("B1", 1)

    def sample(self):
        s = self.stack
        elapsed = time.monotonic() - self.started
        if self.phase == "saturation" and elapsed < WINDOW and elapsed >= self.next_burst:
            for broker in ("B1", "B2"):
                self.publish(broker, 64)
            self.next_burst = time.monotonic() - self.started + 1
        if s.binary:
            require(s.process.poll() is None, "bridge exited during loop observation")
        else:
            state = inspect_app(s)
            require(state["Running"] and not state["OOMKilled"], f"app failed: {state}")
        report, latency = socket_status(s)
        cpu, rss = resources(self.pid)
        elapsed = time.monotonic() - self.started
        rows = [r["since_boot"] for r in report["sessions"]]
        require(len(rows) == 2, "loop must have exactly two shared sessions")
        sample = dict(seconds=elapsed, published=[r["published"] for r in rows],
                      drops=sum(r["dropped_queue_full"] for r in rows),
                      suspected=[r["suspected_loop"] for r in rows],
                      depth=sum(r["current_queue_depth"] for r in rows),
                      topic_drops=sum(r["since_boot"]["dropped_topic_too_long"] for r in report["rules"]),
                      cpu_seconds=cpu - self.baseline_cpu, rss_growth=rss - self.baseline_rss,
                      status_seconds=latency)
        self.samples.append(sample)
        # Persist before assertions: failures retain their measured numbers too.
        with (s.directory / "samples.jsonl").open("a") as output:
            output.write(json.dumps(sample) + "\n")
        require(all(r["published"] <= 20 + 20 * (elapsed + 0.03) for r in rows),
                f"token bucket envelope exceeded: {sample}")
        require(sample["rss_growth"] <= 32 * 1024 * 1024, f"RSS exceeded 32 MiB growth: {sample}")
        require(sample["cpu_seconds"] <= elapsed + 1, f"CPU exceeded one core + 1s: {sample}")
        require(latency <= 2, f"socket exceeded 2s: {sample}")
        require(all(r["connects"] == 1 and r["disconnects"] == 0 for r in rows),
                f"connection lost during observation: {rows}")
        require(all(r[direction] <= 3 for r in rows for direction in
                    ("ingress_queue_depth", "egress_queue_depth")), f"queue capacity exceeded: {sample}")
        if self.phase != "saturation":
            require(sample["drops"] == 0 and sample["depth"] <= 1,
                    f"one seed must neither shed nor accumulate: {sample}")
        if self.phase != "growing":
            require(sample["topic_drops"] == 0, f"unchanged topic rejected: {sample}")
        if elapsed >= WINDOW:
            self.complete()
            self.done = True

    def complete(self):
        s = self.stack
        last = self.samples[-1]
        checkpoints = [next(row for row in self.samples if row["seconds"] >= t)
                       for t in (20, 40, 60)]
        if self.phase == "saturation":
            drops = [row["drops"] for row in checkpoints]
            require(0 < drops[0] < drops[1] < drops[2], f"saturation did not climb: {drops}")
        if self.phase != "growing":
            # Progress at each checkpoint rules out a dead loop passing upper bounds.
            # No minimum rate: a slower scheduler cannot violate the rate envelope.
            for index in (0, 1):
                counts = [row["published"][index] for row in checkpoints]
                require(0 < counts[0] < counts[1] < counts[2], f"loop stopped: {counts}")
            require(all(value > 1 for value in last["suspected"]), f"runtime detector absent: {last}")
        else:
            for row in checkpoints:
                require(sum(row["published"]) == 15 and row["topic_drops"] == 1 and row["depth"] == 0,
                        f"growing topic did not terminate at protocol guard: {row}")
        # Operational budget, not a scheduler-independent timing theorem: drain
        # is configured to 1s; permit 1s extra for process exit / engine overhead.
        stop = time.monotonic()
        if s.binary:
            s.process.terminate()
            require(s.process.wait(timeout=2) == 0, "SIGTERM failed (including OOM/crash)")
        else:
            s.engine_command("kill", "--signal", "TERM", s.app_container, timeout=2)
            state = wait_for("SIGTERM process exit", lambda:
                             (state if not (state := inspect_app(s))["Running"] else None),
                             max(0.001, 2 - (time.monotonic() - stop)))
            require(state["ExitCode"] == 0 and not state["OOMKilled"], f"shutdown failed: {state}")
        shutdown = time.monotonic() - stop
        require(shutdown <= 2, f"SIGTERM exceeded drain + scheduling budget: {shutdown}")
        warnings = loop_warnings(s.log())
        if self.phase != "growing":
            # Detector history is per session: once for this topic on EACH side,
            # despite thousands of receptions over six history expiry windows.
            keys = []
            for line in warnings:
                match = re.search(r'\bsession=(\S+).*\btopic="(loop/seed)"', line)
                require(match, f"unexpected loop warning: {line}")
                keys.append(match.groups())
            require(sorted(keys) == [("B1/shared", TOPIC), ("B2/shared", TOPIC)],
                    f"not exactly one warning per session/topic: {keys}")
        else:
            require(re.search(r'\bERROR\b.*rewritten topic too long; dropped,.*\bbytes=65545\b.*\blimit=65535\b', s.log()),
                    "missing exact topic-length guard ERROR")
        summary = dict(phase=self.phase, retained=self.retained, injected=self.injected,
                       observation_seconds=last["seconds"], published=last["published"],
                       drop_checkpoints=[r["drops"] for r in checkpoints],
                       suspected=last["suspected"], loop_warning_lines=len(warnings),
                       topic_drops=last["topic_drops"], max_depth=max(r["depth"] for r in self.samples),
                       max_rss_growth=max(r["rss_growth"] for r in self.samples),
                       cpu_seconds=last["cpu_seconds"],
                       max_status_seconds=max(r["status_seconds"] for r in self.samples),
                       shutdown_seconds=shutdown)
        (s.directory / "summary.json").write_text(json.dumps(summary, indent=2))
        print("T8b " + json.dumps(summary), flush=True)


def run(stack):
    # Setup is serial (unique ports/containers/sockets); only observations overlap.
    # No worker threads: signals still interrupt the main loop and the driver's
    # finally tears down every registered child, including partially set-up cases.
    cases = [Case(stack.child(f"{phase}-{'retained' if retained else 'ordinary'}"), phase, retained)
             for phase in ("containment", "saturation", "growing") for retained in (False, True)]
    for case in cases:
        case.start()
    event = threading.Event()
    while not all(case.done for case in cases):
        for case in cases:
            if not case.done:
                case.sample()
        # Observation cadence, never a readiness/delivery condition. All cases
        # retain their own start time and receive at least the entire 60s window.
        if not all(case.done for case in cases):
            event.wait(0.25)

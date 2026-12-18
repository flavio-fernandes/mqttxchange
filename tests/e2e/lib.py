"""Shared scenario API: real Mosquitto containers, condition waits, byte transcripts.

All subprocess/network waits have deadlines. Poll intervals only back off a condition
check; no fixed sleep is used to declare readiness, delivery, or recovery.
"""
import http.client
import json
import os
from pathlib import Path
import re
import secrets

import socket
import subprocess
import threading
import time
import uuid


# Mosquitto 2.1.4 multi-platform index; updates require a reviewed commit.
DEFAULT_BROKER_IMAGE = "docker.io/library/eclipse-mosquitto@sha256:fa12172a051310efe5bcb7a6a11b77bd5faacb82cbacd7742aa758bf024fd8e4"


def write_fixture(path, text, mode):
    """Set an explicit mode before writing; never inherit the caller's umask."""
    with path.open("w") as output:
        os.fchmod(output.fileno(), mode)
        output.write(text)


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def command(argv, timeout=30, check=True, visible=False, **kwargs):
    if "input" not in kwargs:
        kwargs.setdefault("stdin", subprocess.DEVNULL)
    result = subprocess.run([str(a) for a in argv], timeout=timeout, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kwargs)
    if visible:
        print(result.stdout + result.stderr, end="", flush=True)
    if check and result.returncode:
        message = f"command failed ({result.returncode}): {argv}\n{result.stdout}{result.stderr}"
        for index, arg in enumerate(argv[:-1]):
            if arg == "-P":
                message = message.replace(str(argv[index + 1]), "[REDACTED]")
        raise AssertionError(message)
    return result


def wait_for(description, condition, timeout=15):
    deadline = time.monotonic() + timeout
    event = threading.Event()
    while True:
        value = condition()
        if value:
            return value
        remaining = deadline - time.monotonic()
        require(remaining > 0, f"timeout ({timeout}s) waiting for {description}")
        event.wait(min(0.05, remaining))


def host_user_args(engine, *, writer=False):
    """Share private fixtures with the invoking user, not the image's default UID.

    Docker's ordinary rootful daemon uses host IDs directly. Rootless Podman
    readers need keep-id as well: --user alone selects a subordinate host UID.
    Fixture writers use its default rootless mapping instead: container root
    maps to the invoking user, not host root. This avoids cold keep-id storage
    remapping exceeding the TLS helper's launch budget on older overlay hosts.
    Apply only to fixture writers and test-app readers, never the broker.
    """
    if writer and Path(engine).name == "podman":
        return ["--userns=host", "--user", "0:0"]
    namespace = ["--userns=keep-id"] if Path(engine).name == "podman" else []
    return [*namespace, "--user", f"{os.getuid()}:{os.getgid()}"]


def run_container(engine, *args, **kwargs):
    """Run a one-shot container and remove its image-declared volumes, even on failure."""
    name = "mqttx-e2e-helper-" + uuid.uuid4().hex
    try:
        # Name before run: a timeout or interrupt may follow daemon creation.
        return command([engine, "run", "--name", name, *args], **kwargs)
    finally:
        command([engine, "rm", "-f", "-v", name], timeout=10)


def free_port(host="127.0.0.1"):
    with socket.socket(socket.AF_INET6 if ":" in host else socket.AF_INET) as sock:
        sock.bind((host, 0))
        return sock.getsockname()[1]


def volume_inventory(engine):
    """All volume names, including anonymous image-declared volumes."""
    return set(command([engine, "volume", "ls", "--format", "{{.Name}}"]).stdout.splitlines())


def loop_warnings(text):
    """Match the runtime detector's WARN event, not a counter or quoted topic."""
    return [line for line in text.splitlines() if re.search(
        r"\bWARN\s+mqttxchange::route::router: suspected loop; recently published topic received on the same session;", line)]


class Subscriber:
    """Capture hex payloads and subscriber-side timestamps; SUBACK is a barrier."""
    def __init__(self, stack, broker, topic, name, qos=1, retained_only=False):
        self.stack = stack
        self.name = name
        self.rows = []
        self.wire = []  # (QoS, retain) aligned with rows; keep byte transcript API.
        self.errors = []
        self.ready = threading.Event()
        self.changed = threading.Condition()
        self.raw = (stack.directory / f"{name}.log").open("w")
        argv = stack.client_command("mosquitto_sub", broker)
        argv[2] = "-t"  # PTY flushes the SUBACK debug line.
        argv += ["-t", topic, "-q", str(qos), "-d", "-F", "MSG:%U\t%q\t%r\t%t\t%x",
                 "-W", str(stack.subscriber_budget)]
        if retained_only:
            argv += ["--retained-only"]
        self.process = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                        text=True, bufsize=1, stdin=subprocess.DEVNULL)
        stack.subscribers.append(self)
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()
        wait_for(f"{name} SUBACK", self._ready, 10)

    def _ready(self):
        self.alive("before SUBACK")
        return self.ready.is_set()

    def alive(self, phase):
        code = self.process.poll()
        require(code is None, f"subscriber {self.name} EARLY EXIT rc={code} {phase}; "
                f"client lifetime bound={self.stack.subscriber_budget}s; inspect {self.name}.log")

    def _read(self):
        assert self.process.stdout is not None
        for line in self.process.stdout:
            self.raw.write(line)
            self.raw.flush()
            if "received SUBACK" in line:
                self.ready.set()
            if line.startswith("MSG:"):
                try:
                    timestamp, qos, retain, topic, payload = line[4:].rstrip("\r\n").split("\t", 4)
                    with self.changed:
                        self.wire.append((int(qos), int(retain)))
                        self.rows.append((float(timestamp), topic, bytes.fromhex(payload)))
                        self.changed.notify_all()
                except ValueError as error:
                    self.errors.append(f"malformed subscriber record: {line!r}: {error}")

    def count(self, count, timeout=15):
        def arrived():
            require(not self.errors, str(self.errors))
            self.alive("while waiting for deliveries")
            return len(self.rows) >= count
        wait_for(f"{self.name}: {count} messages (currently {len(self.rows)})", arrived, timeout)

    def exact(self, expected):
        require(not self.errors, str(self.errors))
        actual = [(topic, payload) for _, topic, payload in self.rows]
        require(actual == expected, f"{self.name} exact transcript: expected {expected!r}, got {actual!r}")

    def no_extra(self, duration=0.3):
        # Extra check only: callers first account for matched/forwarded/drop
        # counters. A quiet pipe alone is never proof of absence on a loaded host.
        with self.changed:
            count = len(self.rows)
            extra = self.changed.wait_for(lambda: len(self.rows) != count, timeout=duration)
        require(not extra, f"{self.name}: unexpected extra delivery: {self.rows[count:]!r}")
        self.alive("during extra-delivery observation")

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
        try:
            self.process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=3)
        self.reader.join(timeout=3)
        self.raw.close()


class Stack:
    def __init__(self, directory, engine, binary, image, broker_image, keep=False):
        self.directory = directory
        directory.mkdir(parents=True, exist_ok=True)
        directory.chmod(0o755)  # broker config readable by the container's unprivileged user
        self.engine, self.binary, self.image = engine, binary, image
        self.broker_image, self.keep = broker_image, keep
        self.prefix = "mqttx-e2e-" + uuid.uuid4().hex[:10]
        self.containers = []
        self.children = []
        self.volumes = set()
        self.brokers = {}
        self.broker_runs = {}
        self.ready_brokers = set()
        self.ports = {}
        self.subscribers = []
        self.process = None
        self.process_log = None
        self.http_port = None
        self.monitor_stop = threading.Event()
        self.monitor_thread = None
        self.monitor_errors = []
        self.samples = []
        self.client = self.prefix + "-client"
        self.subscriber_budget = 480  # Explicit early-exit diagnostic even under --keep.
        self.password = None
        self.generation = 0

    def engine_command(self, *args, **kwargs):
        return command([self.engine, *args], **kwargs)

    def child(self, name):
        """Register an isolated subcase before setup; the driver owns its cleanup."""
        child = Stack(self.directory / name, self.engine, self.binary, self.image,
                      self.broker_image, self.keep)
        self.children.append(child)
        return child

    def add_container(self, name, *args):
        # Register before run: timeout/interrupt may follow actual daemon creation.
        self.containers.append(name)
        argv = ["run", "-d", "--name", name, "--stop-timeout", "1", "--network", "host", *args]
        if name in self.brokers.values():
            # Broker argv contains only mount paths/image, never client passwords.
            self.broker_runs[name] = [self.engine, *argv]
        self.engine_command(*argv)

    def broker_diagnostics(self, broker, name):
        """Collect bounded, mount-only evidence before removing an unready broker."""
        def probe(argv):
            try:
                result = command(argv, timeout=5, check=False)
                return dict(argv=argv, returncode=result.returncode,
                            stdout=result.stdout, stderr=result.stderr)
            except (OSError, subprocess.TimeoutExpired) as error:
                # Do not serialize exception argv/output (may be incomplete).
                return dict(argv=argv, error=type(error).__name__)

        argv = self.broker_runs.get(name, [])
        sources = [arg.split(":", 1)[0] for index, arg in enumerate(argv)
                   if index and argv[index - 1] == "-v"]
        report = dict(broker=broker, container=name, engine=self.engine,
                      engine_version=probe([self.engine, "--version"]),
                      run_argv=argv,
                      inspect_mounts=probe([self.engine, "inspect", "--format", "{{json .Mounts}}", name]),
                      source_paths=[probe(["ls", "-ldn", "--", str(Path(source).parent), source])
                                    for source in sources])
        # No full inspect (Env), config contents, passwords or TLS fixture contents.
        write_fixture(self.directory / f"{broker}-startup.log", json.dumps(report, indent=2) + "\n", 0o600)

    def setup(self, count, rules, policies=None, extra_args=(), auth=False, log_level="info", tls=None, host="127.0.0.1"):
        policies = policies or {}
        self.tls = tls or {}
        self.host = host
        if auth:
            self.password = secrets.token_hex(24)
            # Runtime-only credential; do not let subprocess errors print its argv.
            result = run_container(self.engine, *host_user_args(self.engine, writer=True),
                "--entrypoint", "mosquitto_passwd",
                "-v", f"{self.directory}:/fixtures:Z", self.broker_image,
                "-b", "-c", "/fixtures/passwords", "fixture", self.password, check=False)
            require(result.returncode == 0, "runtime password-file generation failed")
            (self.directory / "passwords").chmod(0o644)
        configs = []
        for number in range(1, count + 1):
            broker = f"B{number}"
            port = free_port(host)
            self.ports[broker] = port
            name = self.prefix + "-" + broker.lower()
            self.brokers[broker] = name
            config = self.directory / f"{broker}.conf"
            security = "allow_anonymous false\npassword_file /fixtures/passwords\n" if auth else "allow_anonymous true\n"
            transport = ""
            if broker in self.tls:
                transport = ("cafile /fixtures/ca.pem\ncertfile /fixtures/server.pem\n"
                             "keyfile /fixtures/server.key\n")
                if self.tls[broker]:
                    transport += "require_certificate true\nuse_identity_as_username true\n"
            # Contains listener settings and paths, never credential values.
            # A bind-mounted host-owned file must also be readable by uid 1883.
            write_fixture(config, f"listener {port} {host}\n{security}{transport}"
                          "persistence false\nlog_type all\nsys_interval 1\n", 0o644)
            self.add_container(name, "-v", f"{config}:/mosquitto/config/mosquitto.conf:ro,z",
                               "-v", f"{self.directory}:/fixtures:ro,z", self.broker_image)
            credentials = {"username": "fixture", "password": self.password} if auth else {}
            if broker in self.tls:
                credentials["tls"] = {"ca_file": str(self.directory / "ca.pem")}
                if self.tls[broker]:
                    credentials["tls"].update(client_cert=str(self.directory / "client.pem"),
                                              client_key=str(self.directory / "client.key"))
            configs.append(dict(name=broker, host=host, port=port,
                                **credentials, **policies.get(broker, {})))
        self.add_container(self.client, "-v", f"{self.directory}:/fixtures:ro,z",
                           "--entrypoint", "tail", self.broker_image, "-f", "/dev/null")
        for broker in self.brokers:
            wait_for(f"{broker} MQTT accepts QoS1 publication", lambda b=broker:
                     command(self.client_command("mosquitto_pub", b) + ["-t", "harness/ready", "-m", "ready", "-q", "1"],
                             timeout=3, check=False).returncode == 0)
            self.ready_brokers.add(broker)
        # brokers.yaml can contain credentials. The test app is explicitly
        # mapped to the host owner under both engines, so 0600 stays private.
        write_fixture(self.directory / "brokers.yaml", json.dumps({"brokers": configs}), 0o600)
        write_fixture(self.directory / "rules.yaml", json.dumps({"rules": rules}), 0o644)
        runtime = self.directory / "runtime"
        runtime.mkdir(mode=0o750)
        # Brokers now demonstrably listen: allocating HTTP earlier lets our own
        # later broker allocation reuse that unreserved port (bind(0) then close).
        self.http_port = free_port()
        args = ["--brokers", str(self.directory / "brokers.yaml"), "--rules", str(self.directory / "rules.yaml"),
                "--status-socket", str(runtime / "status.sock"), "--metrics-listen", f"127.0.0.1:{self.http_port}",
                "--client-id-prefix", self.prefix, "--log-level", log_level, "--drain-timeout", "1s",
                *extra_args]
        self.app_args = args
        self.start_app()
        wait_for("mqttxchange /readyz=200 (http-metrics is required)", lambda: self.http("/readyz")[0] == 200, 20)
        self.wait_subscriptions(rules, policies)
        require(self.http("/healthz")[0] == 200, "startup healthz != 200")

    def start_app(self):
        self.generation += 1
        if self.binary:
            self.process_log = (self.directory / "mqttxchange.log").open("w")
            self.process = subprocess.Popen([self.binary, *self.app_args], stdout=self.process_log,
                stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
        else:
            self.app_container = self.prefix + f"-app-{self.generation}"
            environment = [arg for name in getattr(self, "app_env_names", []) for arg in ("--env", name)]
            self.add_container(self.app_container, *host_user_args(self.engine),
                               "--read-only", "--cap-drop", "ALL",
                               "--security-opt", "no-new-privileges",
                               "-v", f"{self.directory}:{self.directory}:z",
                               *environment, self.image, *self.app_args)

    def stop_app(self):
        if self.binary:
            self.process.terminate()
            require(self.process.wait(timeout=10) == 0, "bridge shutdown failed")
            self.process_log.close()
        else:
            self.engine_command("stop", "--time", "10", self.app_container)
            require(self.engine_command("inspect", "--format", "{{.State.ExitCode}}",
                    self.app_container).stdout.strip() == "0", "bridge shutdown failed")
        (self.directory / f"app-{self.generation}.log").write_text(self.log())

    def wait_subscriptions(self, rules, policies=None):
        policies = policies or {}
        # /readyz proves connection, not SUBACK. Every ingress session must admit
        # publishes before a scenario can send traffic; output-only logs cannot count.
        expected = {}
        for rule in rules:
            broker = rule["in"]
            expected[broker] = expected.get(broker, 0) + 1 if policies.get(broker, {}).get("unique") else 1

        def subscriptions_acknowledged():
            acknowledged = {broker: set() for broker in expected}
            for line in self.log().splitlines():
                if "subscriptions acknowledged; publish admission enabled" not in line:
                    continue
                if line.startswith("{"):
                    fields = json.loads(line).get("fields", {})
                    broker, session = fields.get("broker"), fields.get("session")
                else:
                    match = re.search(r"\bbroker=(\S+) session=(\S+)", line)
                    broker, session = (match[1], match[2]) if match else (None, None)
                if broker in acknowledged and session:
                    acknowledged[broker].add(session)
            return all(len(acknowledged[broker]) >= count for broker, count in expected.items())

        wait_for(f"bridge subscriptions acknowledged ({expected})", subscriptions_acknowledged, 20)

    def client_command(self, tool, broker):
        tls_args = []
        if broker in getattr(self, "tls", {}):
            tls_args = ["--cafile", "/fixtures/ca.pem"]
            if self.tls[broker]:
                tls_args += ["--cert", "/fixtures/client.pem", "--key", "/fixtures/client.key"]
        return [self.engine, "exec", "-i", self.client, tool, "-h", self.host, "-p", str(self.ports[broker]), *tls_args] + (
            ["-u", "fixture", "-P", self.password] if self.password else [])

    def publish(self, broker, topic, payloads):
        values = [str(value) for value in payloads]
        require(all("\n" not in value for value in values), "line publisher cannot accept embedded newline")
        command(self.client_command("mosquitto_pub", broker) + ["-t", topic, "-q", "1", "-l"],
                input="\n".join(values) + "\n", timeout=10)

    def subscribe(self, broker, topic="#", name=None, qos=1, retained_only=False):
        sub = Subscriber(self, broker, topic, name or broker, qos, retained_only)
        return sub

    def http(self, path):
        connection = http.client.HTTPConnection("127.0.0.1", self.http_port, timeout=2)
        try:
            connection.request("GET", path)
            response = connection.getresponse()
            return response.status, response.read().decode()
        except (OSError, http.client.HTTPException):
            return 0, "connection failed"
        finally:
            connection.close()

    def status(self):
        code, body = self.http("/status")
        require(code == 200, f"/status returned {code}: {body}")
        return json.loads(body)

    def cli_status(self):
        args = ["--status-socket", str(self.directory / "runtime/status.sock"), "status", "--json"]
        # A separate CLI also works while the service is stopped (snapshot fallback).
        output = (command([self.binary, *args]) if self.binary else
                  run_container(self.engine, *host_user_args(self.engine),
                                "-v", f"{self.directory}:{self.directory}:z",
                                self.image, *args))
        result = json.loads(output.stdout)
        (self.directory / "cli-status.json").write_text(json.dumps(result, indent=2))
        return result

    def metric(self, family):
        code, body = self.http("/metrics")
        require(code == 200, f"/metrics returned {code}")
        (self.directory / "metrics.txt").write_text(body)
        values = [float(line.rsplit(" ", 1)[1]) for line in body.splitlines()
                  if line.startswith(family + "{") or line.startswith(family + " ")]
        require(values, f"missing metric {family}")
        return sum(values)

    def log(self):
        if not self.binary:
            result = self.engine_command("logs", self.app_container)
            return result.stdout + result.stderr
        return (self.directory / "mqttxchange.log").read_text()

    def connects(self, broker):
        return sum(row["since_boot"]["connects"] for row in self.status()["sessions"] if row["broker"] == broker)

    def depth(self, broker):
        return sum(row["since_boot"]["current_queue_depth"] for row in self.status()["sessions"] if row["broker"] == broker)

    def stop_broker(self, broker):
        self.engine_command("stop", "--time", "1", self.brokers[broker], timeout=10)

    def start_broker(self, broker):
        self.engine_command("start", self.brokers[broker], timeout=10)

    def monitor(self):
        def sample():
            while not self.monitor_stop.is_set():
                health = self.http("/healthz")[0]
                ready = self.http("/readyz")[0]
                alive = self.process.poll() is None if self.process else self.engine_command(
                    "inspect", "--format", "{{.State.Running}}", self.app_container).stdout.strip() == "true"
                self.samples.append((time.monotonic(), health, ready, alive))
                if health != 200 or not alive:
                    self.monitor_errors.append(f"health={health}, process_alive={alive}")
                self.monitor_stop.wait(0.05)
        self.monitor_thread = threading.Thread(target=sample, daemon=True)
        self.monitor_thread.start()
        wait_for("first health monitor sample", lambda: self.samples)

    def check_monitor(self):
        require(not self.monitor_errors, f"continuous health monitor failed: {self.monitor_errors}")
        if self.monitor_thread:
            require(self.monitor_thread.is_alive(), "health monitor unexpectedly stopped")

    def finish(self):
        errors = []
        for child in reversed(self.children):
            try:
                child.finish()
            except Exception as error:
                errors.append(str(error))
        self.monitor_stop.set()
        if self.monitor_thread:
            self.monitor_thread.join(timeout=5)
            (self.directory / "health.json").write_text(json.dumps(self.samples))
        # Always collect all owned logs, even after partial startup or an interrupt.
        for broker, name in self.brokers.items():
            if broker not in self.ready_brokers:
                try:
                    self.broker_diagnostics(broker, name)
                except Exception as error:
                    errors.append(f"{broker} startup diagnostics: {error}")
        for name in self.containers:
            try:
                inspection = self.engine_command("inspect", name, check=False, timeout=5)
                if inspection.returncode == 0:
                    self.volumes.update(mount["Name"] for mount in json.loads(inspection.stdout)[0].get("Mounts", [])
                                        if mount.get("Type") == "volume" and mount.get("Name"))
                result = self.engine_command("logs", name, check=False, timeout=5)
                (self.directory / f"{name}.log").write_text(result.stdout + result.stderr)
            except Exception as error:
                errors.append(str(error))
        for sub in self.subscribers:
            try:
                sub.close()
            except Exception as error:
                errors.append(str(error))
        if self.keep:
            (self.directory / "keep.json").write_text(json.dumps({"engine": self.engine, "containers": self.containers,
                "volumes": sorted(self.volumes),
                "pid": self.process.pid if self.process else None, "http_port": self.http_port}, indent=2))
            print(f"--keep: stack retained; cleanup manifest: {self.directory / 'keep.json'}", flush=True)
        else:
            if self.process and self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(timeout=3)

            for name in reversed(self.containers):
                try:
                    self.engine_command("rm", "-f", "-v", name, timeout=10)
                except Exception as error:
                    errors.append(str(error))
            if self.containers:
                remaining = set(self.engine_command("ps", "-a", "--format", "{{.Names}}").stdout.splitlines())
                leaked_containers = remaining.intersection(self.containers)
                leaked_volumes = volume_inventory(self.engine).intersection(self.volumes)
                if leaked_containers or leaked_volumes:
                    errors.append(f"owned resources remain: containers={sorted(leaked_containers)}, volumes={sorted(leaked_volumes)}")
        if self.process_log:
            self.process_log.close()
        require(not errors, f"cleanup/collection errors: {errors}")


def chain(count, prefix=False, topic="test/data"):
    return [dict({"in": f"B{i}", "out": f"B{i+1}", "topic": topic},
                 **({"prefix": f"{i}>"} if prefix else {})) for i in range(1, count)]


def transcript(topic, values):
    return [(topic, str(value).encode()) for value in values]


def single_rule_counts(stack, forwarded, drops):
    report = stack.cli_status()
    require(report["source"] == "live", "status fell back to a stale snapshot")
    raw = report
    require(len(raw["rules"]) == 1, "expected exactly one rule row")
    counts = raw["rules"][0]["since_boot"]
    require(counts["forwarded"] == forwarded, f"status forwarded: {counts}")
    require(counts["dropped_queue_full"] == drops, f"status drops: {counts}")
    require(stack.metric("mqttxchange_rule_forwarded_total") == forwarded, "metrics forwarded mismatch")
    require(stack.metric("mqttxchange_rule_dropped_queue_full_total") == drops, "metrics drops mismatch")
    return counts


def rule_counts(stack, expected):
    """Closed-workload counts keyed by (input, output, topic).

    Values are (matched, forwarded, dropped). Wait until every input was routed
    and every admitted item sent or dropped, then check equality. A subscriber
    quiet window cannot override this oracle.
    """
    def accounted():
        report = stack.cli_status()
        require(report["source"] == "live", "counter oracle requires live status")
        rows = {(r["label"]["input"], r["label"]["output"], r["label"]["topic"]):
                r["since_boot"] for r in report["rules"]}
        require(rows.keys() == expected.keys(), "unexpected rule identities")
        if any(rows[key]["matched"] < values[0] or
               rows[key]["forwarded"] + rows[key]["dropped_queue_full"] < values[0]
               for key, values in expected.items()):
            return False
        for key, values in expected.items():
            actual = tuple(rows[key][field] for field in ("matched", "forwarded", "dropped_queue_full"))
            require(actual == values, f"rule {key}: expected {values}, got {actual}")
        return report
    report = wait_for("all published inputs accounted by rule counters", accounted)
    for field in ("matched", "forwarded", "throttled_delayed", "dropped_queue_full"):
        require(stack.metric(f"mqttxchange_rule_{field}_total") ==
                sum(r["all_time"][field] for r in report["rules"]), f"metrics disagree: {field}")
    return report

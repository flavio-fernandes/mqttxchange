"""Runtime-only TLS material and bounded CLI/broker helpers for scenario tests."""
import json
from pathlib import Path
import signal

from lib import command, host_user_args, require, run_container, write_fixture


def cli(s, *args, env=None):
    flags = ["--brokers", str(s.directory / "brokers.yaml"),
             "--rules", str(s.directory / "rules.yaml"), *args]
    if s.binary:
        return command([s.binary, *flags], env=env, check=False, timeout=20)
    return run_container(s.engine, *host_user_args(s.engine),
        "--network", "host", "-v", f"{s.directory}:{s.directory}:z",
        *(["--env", "MQTTX_B4_PW"] if env else []), s.image, *flags,
        env=env, check=False, timeout=20)


def brokers(s):
    return json.loads((s.directory / "brokers.yaml").read_text())


def write_brokers(s, value):
    write_fixture(s.directory / "brokers.yaml", json.dumps(value), 0o600)


def broker_log(s, broker):
    result = s.engine_command("logs", s.brokers[broker])
    return result.stdout + result.stderr


def hup(s):
    if s.binary:
        s.process.send_signal(signal.SIGHUP)
    else:
        s.engine_command("kill", "--signal", "HUP", s.app_container)


def publish_one(s, broker, topic, payload=None, qos=1, retain=False):
    args = ["-t", topic, "-q", str(qos)]
    args += ["-n"] if payload is None else ["-m", payload]
    if retain:
        args += ["-r"]
    command(s.client_command("mosquitto_pub", broker) + args, timeout=10)


def tls_material(s):
    # Keys are generated ONLY inside the private run artifacts, never in source.
    script = Path(__file__).with_name("tls-fixture.sh")
    result = run_container(s.engine, *host_user_args(s.engine, writer=True), "-v", f"{s.directory}:/fixtures:Z",
        "-v", f"{script}:/generate.sh:ro,Z", "docker.io/library/rust:1-bookworm",
        "sh", "/generate.sh", check=False, timeout=90)
    require(result.returncode == 0, "runtime TLS generation failed (no key material printed)")

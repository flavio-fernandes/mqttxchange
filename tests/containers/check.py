#!/usr/bin/env python3
"""Exercise the real Compose quickstart and inspect its runtime restrictions.

Run after building localhost/mqttxchange:local. Supports Docker Compose and Podman
Compose without relying on their different JSON `compose ps` formats.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time


# Allow isolated proofs without deleting another run's retained evidence.
PROJECT = os.environ.get("COMPOSE_PROJECT_NAME", "mqttx-container-check")
SERVICES = ("broker-a", "broker-b", "mqttxchange", "demo")


def run(*args, timeout=90, check=True):
    result = subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True,
                            text=True, timeout=timeout, check=False)
    if check and result.returncode:
        raise RuntimeError(f"{args}: exit {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result


def container(engine, service, required=True):
    ids = run(engine, "ps", "-a", "-q", "--filter",
              f"label=com.docker.compose.project={PROJECT}", "--filter",
              f"label=com.docker.compose.service={service}").stdout.split()
    if not ids and not required:
        return None
    if len(ids) != 1:
        raise RuntimeError(f"{PROJECT}/{service}: expected one container, found {len(ids)}")
    return ids[0]


def inspect(engine, cid):
    return json.loads(run(engine, "inspect", cid).stdout)[0]


def healthy(engine, service, cid):
    deadline = time.monotonic() + 60
    # Inspect the engine, not Compose's exit code: older providers mask failures.
    while True:
        state = inspect(engine, cid)["State"]
        health = state.get("Health", {}).get("Status") or "missing"
        if not state["Running"] or health in ("unhealthy", "missing"):
            raise RuntimeError(f"{PROJECT}/{service}: running={state['Running']} health={health}")
        if health == "healthy":
            print(f"{service}: container exists and healthy", flush=True)
            return
        if time.monotonic() >= deadline:
            raise TimeoutError(f"{PROJECT}/{service}: health remained {health}")
        time.sleep(0.2)


def main():
    engine = sys.argv[1]
    if engine not in ("docker", "podman"):
        raise ValueError("expected docker or podman")
    root = Path(__file__).resolve().parents[2]
    compose = (engine, "compose", "-f", str(root / "compose.yaml"), "-p", PROJECT)
    volumes = (f"{PROJECT}_socket", f"{PROJECT}_status")
    # Fresh named volumes must be seeded by the image, not by an earlier run.
    for name in volumes:
        if run(engine, "volume", "inspect", name, check=False).returncode == 0:
            raise RuntimeError(f"proof requires a fresh volume: {name}")
    started = time.monotonic()
    try:
        # Image build is deliberately separate from this bounded runtime proof.
        print(f"$ {engine} compose up -d --no-build", flush=True)
        run(*compose, "up", "-d", "--no-build", timeout=120)
        containers = {service: container(engine, service) for service in SERVICES}
        for service in SERVICES[:-1]:
            healthy(engine, service, containers[service])
        demo = containers["demo"]
        deadline = time.monotonic() + 60
        # The demo is a one-shot, so successful exit replaces a healthcheck.
        while inspect(engine, demo)["State"]["Running"]:
            if time.monotonic() >= deadline:
                raise TimeoutError("demo did not finish within its delivery deadline")
            time.sleep(0.2)
        assert inspect(engine, demo)["State"]["ExitCode"] == 0, "demo failed"
        output = run(engine, "logs", demo).stdout
        assert "bridged/demo/hello edge:hello" in output, output
        assert "demo: PASS" in output, output
        print(output.strip())
        print(f"demo elapsed: {time.monotonic() - started:.2f}s")
        bridge = containers["mqttxchange"]
        for endpoint in ("healthz", "readyz"):
            response = run(engine, "exec", bridge, "wget", "-S", "-O", "/dev/null",
                           f"http://127.0.0.1:9090/{endpoint}")
            assert "200 OK" in response.stderr, response.stderr
            print(f"/{endpoint}: HTTP 200 OK")
        assert run(engine, "exec", bridge, "id", "-u").stdout.strip() == "10001"
        info = inspect(engine, bridge)
        assert info["HostConfig"]["ReadonlyRootfs"]
        state = run(engine, "exec", bridge, "cat", "/proc/1/status").stdout
        fields = dict(line.split(":", 1) for line in state.splitlines() if ":" in line)
        for name in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
            assert int(fields[name].strip(), 16) == 0, name
        assert fields["NoNewPrivs"].strip() == "1"
        mounts = run(engine, "exec", bridge, "cat", "/proc/mounts").stdout.splitlines()
        config = [row.split() for row in mounts if row.split()[1] == "/etc/mqttxchange"]
        assert len(config) == 1 and "ro" in config[0][3].split(",")
        for path, volume in zip(("/run/mqttxchange", "/var/lib/mqttxchange"), volumes):
            assert any(m["Destination"] == path and m["Type"] == "volume"
                       and m["Name"] == volume and m["RW"] for m in info["Mounts"]), path
            assert run(engine, "exec", bridge, "stat", "-c", "%u:%g:%a", path).stdout.strip() == "10001:10001:750"
        run(engine, "exec", bridge, "test", "-S", "/run/mqttxchange/status.sock")

        def status():
            report = json.loads(run(engine, "exec", bridge, "mqttxchange", "status",
                                    "--status-socket", "/run/mqttxchange/status.sock",
                                    "--json").stdout)
            assert report["source"] == "live", "status must answer over the socket"
            return report

        before = status()
        forwarded = before["total_all_time"]["forwarded"]
        assert forwarded >= 1
        # Graceful stop flushes counters; live status after start proves socket reuse
        # and restored totals, not merely the presence of a snapshot file.
        run(*compose, "stop", "mqttxchange")
        run(*compose, "start", "mqttxchange")
        healthy(engine, "mqttxchange", bridge)
        run(engine, "exec", bridge, "test", "-s", "/var/lib/mqttxchange/status.yaml")
        after = status()
        assert after["boot_at"] > before["boot_at"]
        assert after["total_all_time"]["forwarded"] >= forwarded
        print("hardening: uid=10001 read-only-rootfs configs=ro named-volumes=10001:10001:750 caps=0 no-new-privileges=1")
        print("status: live socket after restart; forwarded counters persisted")
        print(f"container check: PASS ({engine} compose)")
    finally:
        # Only this proof's project is stopped; diagnostics omit broker addresses.
        result = run(*compose, "logs", "--no-color", "demo", check=False)
        if result.returncode == 0:
            print(result.stdout.strip())
        run(*compose, "down", "--volumes", timeout=90)
        for service in SERVICES:
            assert container(engine, service, required=False) is None, service
        for name in volumes:
            assert run(engine, "volume", "inspect", name, check=False).returncode != 0, name
        print("teardown: project containers and named volumes absent")


if __name__ == "__main__":
    main()

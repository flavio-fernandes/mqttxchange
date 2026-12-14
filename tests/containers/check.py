#!/usr/bin/env python3
"""Exercise the real Compose quickstart and inspect its runtime restrictions.

Run after building localhost/mqttxchange:local. Supports Docker Compose and Podman
Compose without relying on their different JSON `compose ps` formats.
"""
import json
from pathlib import Path
import subprocess
import sys
import time


def run(*args, timeout=90, check=True):
    result = subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True,
                            text=True, timeout=timeout, check=False)
    if check and result.returncode:
        raise RuntimeError(f"{args}: exit {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result


def main():
    engine = sys.argv[1]
    if engine not in ("docker", "podman"):
        raise ValueError("expected docker or podman")
    root = Path(__file__).resolve().parents[2]
    compose = (engine, "compose", "-f", str(root / "compose.yaml"), "-p", "mqttx-container-check")

    def container(service):
        return run(engine, "ps", "-a", "-q", "--filter",
                   "label=com.docker.compose.project=mqttx-container-check",
                   "--filter", f"label=com.docker.compose.service={service}").stdout.strip()

    def inspect(cid):
        return json.loads(run(engine, "inspect", cid).stdout)[0]

    started = time.monotonic()
    try:
        # Image build is deliberately separate from this bounded runtime proof.
        print(f"$ {engine} compose up -d --no-build", flush=True)
        run(*compose, "up", "-d", "--no-build", timeout=120)
        demo = container("demo")
        deadline = time.monotonic() + 60
        # Exit code plus exact payload proves this subscriber received the route.
        while inspect(demo)["State"]["Running"]:
            if time.monotonic() >= deadline:
                raise TimeoutError("demo did not finish within its delivery deadline")
            time.sleep(0.2)
        assert inspect(demo)["State"]["ExitCode"] == 0, "demo failed"
        output = run(engine, "logs", demo).stdout
        assert "bridged/demo/hello edge:hello" in output, output
        assert "demo: PASS" in output, output
        print(output.strip())
        print(f"demo elapsed: {time.monotonic() - started:.2f}s")
        bridge = container("mqttxchange")
        for endpoint in ("healthz", "readyz"):
            response = run(engine, "exec", bridge, "wget", "-S", "-O", "/dev/null",
                           f"http://127.0.0.1:9090/{endpoint}")
            assert "200 OK" in response.stderr, response.stderr
            print(f"/{endpoint}: HTTP 200 OK")
        assert run(engine, "exec", bridge, "id", "-u").stdout.strip() == "10001"
        info = inspect(bridge)
        assert info["HostConfig"]["ReadonlyRootfs"]
        state = run(engine, "exec", bridge, "cat", "/proc/1/status").stdout
        fields = dict(line.split(":", 1) for line in state.splitlines() if ":" in line)
        for name in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
            assert int(fields[name].strip(), 16) == 0, name
        assert fields["NoNewPrivs"].strip() == "1"
        mounts = run(engine, "exec", bridge, "cat", "/proc/mounts").stdout.splitlines()
        config = [row.split() for row in mounts if row.split()[1] == "/etc/mqttxchange"]
        assert len(config) == 1 and "ro" in config[0][3].split(",")
        assert any(row.split()[1:3] == ["/run/mqttxchange", "tmpfs"] for row in mounts)
        run(engine, "exec", bridge, "test", "-S", "/run/mqttxchange/status.sock")
        # Graceful stop flushes atomic counters; start on the SAME named volume
        # proves both ownership and reuse, not just a writable empty directory.
        run(*compose, "stop", "mqttxchange")
        run(*compose, "start", "mqttxchange")
        run(engine, "exec", bridge, "test", "-s", "/var/lib/mqttxchange/status.yaml")
        print("hardening: uid=10001 read-only-rootfs configs=ro tmpfs=present caps=0 no-new-privileges=1")
        print("status: socket present; snapshot persisted across restart")
        print(f"container check: PASS ({engine} compose)")
    finally:
        # Only this proof's project is stopped; diagnostics omit broker addresses.
        result = run(*compose, "logs", "--no-color", "demo", check=False)
        if result.returncode == 0:
            print(result.stdout.strip())
        run(*compose, "down", "--volumes", timeout=90)


if __name__ == "__main__":
    main()

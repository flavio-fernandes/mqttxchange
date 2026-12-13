#!/usr/bin/env python3
"""Compatibility entry point: T8b is now a discovered, asserted scenario."""
import argparse
import os
from pathlib import Path

from lib import command, loop_warnings  # re-export for the matcher regression


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    parser.add_argument("--artifacts", type=Path)
    args = parser.parse_args()
    env = dict(os.environ, MQTTX_BIN=str(Path(args.binary).resolve(strict=True)))
    if args.artifacts:
        env["E2E_ARTIFACTS"] = str(args.artifacts.resolve())
    return command([str(Path(__file__).with_name("run.sh")), "T8b"],
                   env=env, timeout=500, visible=True, check=False).returncode


if __name__ == "__main__":
    raise SystemExit(main())

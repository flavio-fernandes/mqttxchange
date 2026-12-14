#!/usr/bin/env python3
"""Checker regressions: provider success never substitutes for engine state."""
import subprocess
import unittest
from unittest.mock import patch

import check


class ContainerChecks(unittest.TestCase):
    def test_missing_service_names_the_service(self):
        success = subprocess.CompletedProcess([], 0, stdout="", stderr="")
        with patch.object(check, "run", return_value=success):
            with self.assertRaisesRegex(RuntimeError, "mqttx-container-check/mqttxchange.*found 0"):
                check.container("podman", "mqttxchange")
            self.assertIsNone(check.container("podman", "mqttxchange", required=False))

    def test_duplicate_service_is_not_accepted(self):
        success = subprocess.CompletedProcess([], 0, stdout="one\ntwo\n", stderr="")
        with patch.object(check, "run", return_value=success):
            with self.assertRaisesRegex(RuntimeError, "broker-a.*found 2"):
                check.container("docker", "broker-a")

    def test_unhealthy_stopped_and_missing_health_fail(self):
        for state in ({"Running": False, "Health": {"Status": "healthy"}},
                      {"Running": True, "Health": {"Status": "unhealthy"}},
                      {"Running": True, "Health": {"Status": ""}},
                      {"Running": True}):
            with self.subTest(state=state), patch.object(check, "inspect", return_value={"State": state}):
                with self.assertRaisesRegex(RuntimeError, "mqttx-container-check/broker-b"):
                    check.healthy("podman", "broker-b", "id")

    def test_healthy_running_service_passes(self):
        state = {"State": {"Running": True, "Health": {"Status": "healthy"}}}
        with patch.object(check, "inspect", return_value=state):
            check.healthy("docker", "mqttxchange", "id")

    def test_starting_is_bounded(self):
        state = {"State": {"Running": True, "Health": {"Status": "starting"}}}
        with patch.object(check, "inspect", return_value=state), \
                patch.object(check.time, "monotonic", side_effect=[0, 61]):
            with self.assertRaisesRegex(TimeoutError, "mqttxchange.*starting"):
                check.healthy("docker", "mqttxchange", "id")


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Quickstart orchestration regressions; real Docker is covered separately."""
from contextlib import ExitStack, redirect_stdout
import io
import subprocess
import unittest
from unittest.mock import patch

import check


class QuickstartChecks(unittest.TestCase):
    def test_build_uses_compose_with_plain_logs_and_a_separate_deadline(self):
        compose = ("docker", "compose", "-f", "compose.yaml", "-p", "proof")
        with patch.object(check.subprocess, "run") as run:
            check.build_quickstart(compose)
        args, kwargs = run.call_args
        self.assertEqual(args[0], (*compose, "build"))
        self.assertTrue(kwargs["check"])
        self.assertEqual(kwargs["timeout"], 1500)
        self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
        self.assertEqual(kwargs["env"]["BUILDKIT_PROGRESS"], "plain")
        self.assertEqual(kwargs["env"]["COMPOSE_PROGRESS"], "plain")
        self.assertNotIn("capture_output", kwargs)

    def exercise_failure(self, *, quickstart=True, build_failure=None,
                         leak=None, existing_volume=False):
        calls = []
        output = io.StringIO()

        def run(*args, **kwargs):
            calls.append(args)
            rc = int(not existing_volume) if args[1:3] == ("volume", "inspect") else 0
            return subprocess.CompletedProcess(args, rc, stdout="", stderr="")

        def build(compose):
            calls.append((*compose, "build"))
            if build_failure:
                raise build_failure

        def container(engine, service, required=True):
            if required:
                raise RuntimeError("runtime sentinel")
            return None

        after = ({"foreign-container"}, {"foreign-volume"})
        if leak == "container":
            after[0].add("orphan")
        if leak == "volume":
            after[1].add("anonymous-orphan")
        argv = ["check.py", "docker"] + (["--quickstart"] if quickstart else [])
        with ExitStack() as stack:
            stack.enter_context(patch.object(check.sys, "argv", argv))
            stack.enter_context(patch.object(check, "run", side_effect=run))
            stack.enter_context(patch.object(check, "build_quickstart", side_effect=build))
            stack.enter_context(patch.object(check, "container", side_effect=container))
            stack.enter_context(patch.object(check, "inventory", side_effect=[
                ({"foreign-container"}, {"foreign-volume"}), after]))
            stack.enter_context(redirect_stdout(output))
            with self.assertRaises((RuntimeError, AssertionError, subprocess.TimeoutExpired)) as error:
                check.main()
        self.assertNotIn("quickstart: PASS", output.getvalue())
        return calls, str(error.exception)

    def test_compose_build_precedes_up_and_failure_still_tears_down(self):
        calls, error = self.exercise_failure()
        build = next(i for i, cmd in enumerate(calls) if cmd[-1:] == ("build",))
        up = next(i for i, cmd in enumerate(calls) if cmd[-2:] == ("up", "-d"))
        down = next(i for i, cmd in enumerate(calls) if cmd[-2:] == ("down", "--volumes"))
        self.assertLess(build, up)
        self.assertLess(up, down)
        self.assertIn("runtime sentinel", error)

    def test_build_failure_and_timeout_never_start_a_cached_image(self):
        for failure in (RuntimeError("build failed"), subprocess.TimeoutExpired("build", 1500)):
            with self.subTest(failure=failure):
                calls, _ = self.exercise_failure(build_failure=failure)
                self.assertFalse(any("up" in cmd for cmd in calls))
                self.assertTrue(any(cmd[-2:] == ("down", "--volumes") for cmd in calls))

    def test_image_path_keeps_no_build(self):
        calls, _ = self.exercise_failure(quickstart=False)
        self.assertFalse(any(cmd[-1:] == ("build",) for cmd in calls))
        self.assertTrue(any(cmd[-3:] == ("up", "-d", "--no-build") for cmd in calls))

    def test_new_anonymous_volume_and_unexpected_container_are_failures(self):
        for leak in ("container", "volume"):
            with self.subTest(leak=leak):
                _, error = self.exercise_failure(leak=leak)
                self.assertIn(f"surviving {leak}s", error)

    def test_existing_project_volume_is_not_deleted_or_built_over(self):
        calls, error = self.exercise_failure(existing_volume=True)
        self.assertIn("proof requires a fresh volume", error)
        self.assertFalse(any("compose" in cmd for cmd in calls))

    def test_inventory_includes_all_containers_and_volumes(self):
        results = [subprocess.CompletedProcess([], 0, "running\nstopped\n", ""),
                   subprocess.CompletedProcess([], 0, "named\nanonymous\n", "")]
        with patch.object(check, "run", side_effect=results) as run:
            self.assertEqual(check.inventory("docker"),
                             ({"running", "stopped"}, {"named", "anonymous"}))
        self.assertEqual(run.call_args_list[0].args,
                         ("docker", "ps", "-a", "-q", "--no-trunc"))
        self.assertEqual(run.call_args_list[1].args, ("docker", "volume", "ls", "-q"))


if __name__ == "__main__":
    unittest.main()

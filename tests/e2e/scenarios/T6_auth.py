"""Environment-sourced credentials; bad password is named and retries are bounded in logs."""
import re
import os
import secrets
import time

from fixtures import broker_log, brokers, cli, write_brokers
from lib import chain, require, rule_counts, transcript, wait_for


def run(s):
    rules = chain(2)
    s.setup(2, rules, auth=True)
    s.stop_app()
    config = brokers(s)
    config["brokers"][1]["password"] = "${MQTTX_B4_PW}"
    write_brokers(s, config)
    previous = os.environ.get("MQTTX_B4_PW")
    wrong = secrets.token_hex(24)
    try:
        os.environ["MQTTX_B4_PW"] = s.password
        # Image mode receives the variable without putting its value in argv.
        if not s.binary:
            # start_app's image invocation inherits only explicitly named variables.
            s.app_env_names = ["MQTTX_B4_PW"]
        s.start_app()
        wait_for("environment-authenticated bridge ready", lambda: s.http("/readyz")[0] == 200, 20)
        s.wait_subscriptions(rules)
        sub = s.subscribe("B2")
        s.publish("B1", "test/data", ["auth-proof"])
        sub.count(1)
        rule_counts(s, {("B1", "B2", "test/data"): (1, 1, 0)})
        sub.exact(transcript("test/data", ["auth-proof"]))
        s.stop_app()
        os.environ["MQTTX_B4_PW"] = wrong
        probe = cli(s, "--probe", env=os.environ.copy())
        require(probe.returncode != 0, "wrong password probe succeeded")
        require("probe broker=B2 " in probe.stdout and "result=auth-failure" in probe.stdout,
                "probe did not name B2 authentication failure")
        require(s.password not in probe.stdout + probe.stderr and wrong not in probe.stdout + probe.stderr,
                "probe leaked a generated credential")
        before = len(broker_log(s, "B2"))
        started = time.monotonic()
        s.start_app()
        # Broker rejections, not elapsed sleep, establish multiple actual retries.
        def rejected():
            text = broker_log(s, "B2")[before:]
            return sum("mqttxc-" in line and "not authorised" in line for line in text.splitlines()) >= 3
        wait_for("three broker-confirmed bad-password attempts", rejected, 30)
        require(s.http("/healthz")[0] == 200, "bad password crashed/unhealthy service")
        require(s.http("/readyz")[0] == 503, "bad password incorrectly ready")
        s.stop_app()  # Flush logs before counting; delayed pipe output cannot pass.
        text = s.log()
        require(s.password not in text and wrong not in text, "service leaked a generated credential")
        errors = [line for line in text.splitlines() if re.search(r'state="?auth-failure"?', line)]
        require(errors and all("ERROR" in e and "broker=B2" in e and "credentials" in e for e in errors),
                "missing clear broker-named authentication ERROR")
        # Product text logs deliberately omit timestamps. The count envelope
        # permits one initial error plus one per elapsed minute; a slow scheduler
        # loosens this bound, never causes an artificial too-fast failure.
        require(len(errors) <= 1 + (time.monotonic() - started) // 60,
                "repeated auth errors were not rate limited to one per minute")
        print(f"T6: env credential forwarded; wrong-password probe names B2; >=3 broker rejections, {len(errors)} rate-limited ERROR(s); health survived; no password leaks")
    finally:
        if previous is None:
            os.environ.pop("MQTTX_B4_PW", None)
        else:
            os.environ["MQTTX_B4_PW"] = previous

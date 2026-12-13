"""Real authenticated traffic at info/debug/trace; no credential in any log."""
import json
import re

from lib import chain, require, rule_counts, transcript, wait_for


def run(s):
    rules = chain(2)
    s.setup(2, rules, auth=True)
    sub = s.subscribe("B2")
    received = []
    for index, level in enumerate(("info", "debug", "trace")):
        if index:
            s.app_args[s.app_args.index("--log-level") + 1] = level
            s.start_app()
            wait_for(f"{level}: all sessions connected", lambda: s.http("/readyz")[0] == 200, 20)
            s.wait_subscriptions(rules)
        payloads = [f"log-payload-{level}-{i}" for i in range(4)]
        s.publish("B1", "test/data", payloads)
        received.extend(payloads)
        sub.count(len(received))
        rule_counts(s, {("B1", "B2", "test/data"): (4, 4, 0)})
        sub.exact(transcript("test/data", received))
        # Shutdown flushes the whole log: a quiet tail cannot hide a late event.
        s.stop_app()
        text = s.log()
        require(s.password not in text, f"generated password leaked at {level}")
        messages = [line for line in text.splitlines() if "mqttxchange::messages:" in line]
        if level == "info":
            require(not messages, "info emitted per-message events")
        else:
            for direction in ("in", "out"):
                rows = [line for line in messages if re.search(r'\bdir="?' + direction + r'"?(?:\s|$)', line)]
                require(len(rows) == len(payloads), f"{level}: not exactly one {direction} event per message")
                require(all(level.upper() in row and 'topic="test/data"' in row for row in rows),
                        f"{level}: wrong message level/topic")
                if level == "trace":
                    require(all("payload=" + json.dumps(payload) in row for row, payload in zip(rows, payloads)),
                            "trace payloads differ from forwarded bytes")
                else:
                    require(all("payload=" not in row for row in rows), "debug emitted payload")
        if level != "trace":
            require(all(payload not in text for payload in payloads), f"{level} leaked payload outside trace")
        print(f"T13 {level}: forwarded=4; message events={len(messages)}; whole-log password scan clean")

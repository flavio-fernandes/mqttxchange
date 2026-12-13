"""Broker-owned connection records distinguish per-rule and shared sessions."""
import re

from fixtures import broker_log, brokers, write_brokers
from lib import require, rule_counts, wait_for


def run(s):
    rules = [{"in": "B1", "out": "B2", "topic": topic} for topic in ("test/a", "test/b")]
    s.setup(2, rules, {"B1": {"unique": True}})
    sub = s.subscribe("B2")
    expected = []
    offset = 0
    for unique, count in ((True, 2), (False, 1)):
        if not unique:
            config = brokers(s)
            config["brokers"][0]["unique"] = False
            write_brokers(s, config)
            offset = len(broker_log(s, "B1"))
            s.start_app()
            wait_for("shared-session readiness", lambda: s.http("/readyz")[0] == 200, 20)
            s.wait_subscriptions(rules)
        for topic in ("test/a", "test/b"):
            payload = str(unique)
            s.publish("B1", topic, [payload])
            expected.append((topic, payload.encode()))
        sub.count(len(expected))
        rule_counts(s, {("B1", "B2", topic): (1, 1, 0) for topic in ("test/a", "test/b")})
        sub.exact(expected)
        s.stop_app()  # Broker disconnect records close this phase before counting.
        text = broker_log(s, "B1")[offset:]
        ids = re.findall(r"New client connected .* as (\S+) ", text)
        ids = [value for value in ids if value.startswith("mqttxc-")]
        require(len(ids) == count and len(set(ids)) == count,
                f"unique={unique}: broker observed {len(ids)} connections/{len(set(ids))} IDs, expected {count}")
        print(f"T7 unique={unique}: broker confirmed exactly {count} distinct client IDs; both rules forwarded")

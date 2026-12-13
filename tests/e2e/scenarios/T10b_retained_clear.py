"""A retained tombstone is empty on the wire, never a retained prefix string."""
from fixtures import publish_one
from lib import require, rule_counts, wait_for


SYS_RETAINED = "$SYS/broker/retained messages"


def run(s):
    s.setup(2, [{"in": "B1", "out": "B2", "topic": "test/value", "prefix": "edge1:"}])
    state = s.subscribe("B2", SYS_RETAINED, "broker-retained-state")
    state.count(1)
    baseline = int(state.rows[-1][2])
    publish_one(s, "B1", "test/value", "value", retain=True)
    rule_counts(s, {("B1", "B2", "test/value"): (1, 1, 0)})
    # Mosquitto's own retained-store gauge is independent of bridge counters and
    # subscriber timing. No other application retained writes exist in this stack.
    wait_for("broker retained store grew by exactly one", lambda: int(state.rows[-1][2]) == baseline + 1)
    fresh = s.subscribe("B2", "test/value", "fresh-value")
    fresh.count(1)
    fresh.exact([("test/value", b"edge1:value")])
    require(fresh.wire == [(1, 1)], "fresh retained value lost retain flag")
    publish_one(s, "B1", "test/value", retain=True)
    rule_counts(s, {("B1", "B2", "test/value"): (2, 2, 0)})
    fresh.count(2)
    fresh.exact([("test/value", b"edge1:value"), ("test/value", b"")])
    wait_for("broker retained store returned to baseline after tombstone",
             lambda: int(state.rows[-1][2]) == baseline)
    # SUBACK plus a following same-connection delivery is an ordering barrier:
    # Mosquitto schedules retained replay before processing this later publication.
    after = s.subscribe("B2", "test/#", "fresh-after-clear")
    publish_one(s, "B2", "test/barrier", "after-clear")
    after.count(1)
    after.exact([("test/barrier", b"after-clear")])
    after.no_extra()  # Supplemental only; broker store and ordered barrier decide.
    print("T10b: retained edge1:value replayed; clear forwarded zero bytes; broker retained count returned to baseline; new subscriber saw only ordered barrier")

"""A retained tombstone is empty on the wire, never a retained prefix string."""
from fixtures import publish_one
from lib import require, rule_counts


def retained_snapshot(s, name, expected):
    """Read B2's retained store through a fresh, finite retained-only client."""
    state = s.subscribe("B2", "test/#", name, retained_only=True)
    # SUBACK alone does not close a replay: Mosquitto queues the retained messages
    # before handling this later live publication. --retained-only exits on that
    # non-retained message without emitting it, giving a positive end-of-snapshot.
    publish_one(s, "B2", "test/barrier", name)
    require(state.process.wait(timeout=15) == 0, f"{name}: retained-only client failed")
    # Drain the pipe through EOF before asserting absence, even on a loaded host.
    state.reader.join(timeout=15)
    require(not state.reader.is_alive(), f"{name}: transcript reader did not reach EOF")
    state.exact(expected)
    require(state.wire == [(1, 1)] * len(expected), f"{name}: non-retained/wrong-QoS replay")
    print(f"T10b: {name}: retained-only snapshot rows={len(state.rows)}, client exit=0, reader EOF")


def run(s):
    s.setup(2, [{"in": "B1", "out": "B2", "topic": "test/value", "prefix": "edge1:"}])
    publish_one(s, "B1", "test/value", "value", retain=True)
    rule_counts(s, {("B1", "B2", "test/value"): (1, 1, 0)})
    fresh = s.subscribe("B2", "test/value", "fresh-value")
    fresh.count(1)
    fresh.exact([("test/value", b"edge1:value")])
    require(fresh.wire == [(1, 1)], "fresh retained value lost retain flag")
    retained_snapshot(s, "broker-before-clear", [("test/value", b"edge1:value")])

    publish_one(s, "B1", "test/value", retain=True)
    rule_counts(s, {("B1", "B2", "test/value"): (2, 2, 0)})
    # Observing the live tombstone proves B2 processed it, not just that the
    # bridge handed it to an outgoing queue, before the new subscribers connect.
    fresh.count(2)
    fresh.exact([("test/value", b"edge1:value"), ("test/value", b"")])
    retained_snapshot(s, "broker-after-clear", [])

    # Independently check a fresh ordinary subscriber. The same ordered barrier
    # closes replay; no delivery at all is permitted on test/value after clearing.
    after = s.subscribe("B2", "test/#", "fresh-after-clear")
    publish_one(s, "B2", "test/barrier", "after-clear")
    after.count(1)
    after.exact([("test/barrier", b"after-clear")])
    after.no_extra()  # Supplemental only; finite retained snapshot decides absence.
    print("T10b: retained edge1:value replayed; clear forwarded zero bytes; fresh retained-only query empty; ordinary subscriber saw only ordered barrier")

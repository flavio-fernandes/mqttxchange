"""SIGHUP with concurrent traffic and a paced backlog; no connection is broken."""
import json
import threading
import time

from fixtures import broker_log, brokers, hup, write_brokers
from lib import require, rule_counts, transcript, wait_for


def run(s):
    rules = [{"in": "B1", "out": "B2", "topic": "queued/data"},
             {"in": "B1", "out": "B3", "topic": "live/data"}]
    s.setup(3, rules, {"B2": {"throttle": "1/1s", "queue": 30}})
    queued, live = s.subscribe("B2", "queued/data", "queued"), s.subscribe("B3", "live/data", "live")
    before = s.connects("B1")
    baseline_log = s.log()
    stop, errors, sent = threading.Event(), [], []
    def traffic():
        deadline = time.monotonic() + 45
        try:
            while not stop.is_set():
                require(time.monotonic() < deadline, "reload traffic producer exceeded its deadline")
                value = len(sent) + 1
                s.publish("B1", "live/data", [value])
                live.count(value)
                sent.append(value)
        except Exception as error:
            errors.append(error)
    worker = threading.Thread(target=traffic, daemon=True)
    worker.start()
    try:
        wait_for("live producer has delivered before SIGHUP", lambda: sent or errors)
        require(not errors, "traffic producer failed before reload")
        config = brokers(s)
        config["brokers"][1]["throttle"] = "1/2s"
        write_brokers(s, config)
        rules.append({"in": "B1", "out": "B3", "topic": "new/data", "prefix": "added:"})
        (s.directory / "rules.yaml").write_text(json.dumps({"rules": rules}))
        # Pacing, not an outage, holds the burst. The subscriber keeps its SUBACK
        # and connection throughout; a draining queue's exact depth is not a barrier.
        s.publish("B1", "queued/data", range(1, 7))
        # Cumulative admission is stable even if some messages have already drained.
        wait_for("all six inputs admitted before SIGHUP", lambda: any(
            row["label"]["topic"] == "queued/data" and row["since_boot"]["matched"] == 6
            for row in s.status()["rules"]))
        hup(s)
        # Fresh appended acknowledgment proves the changed filter reached SUBACK;
        # the old startup acknowledgment cannot satisfy this reload barrier.
        def reloaded():
            text = s.log()[len(baseline_log):]
            return "configuration reloaded; snapshot swapped" in text and any(
                "broker=B1 " in line and "subscriptions acknowledged; publish admission enabled" in line
                for line in text.splitlines())
        wait_for("reload swap and fresh B1 subscription acknowledgment", reloaded)
        reload_observed = time.time()
        after_reload = len(sent)
        wait_for("producer delivers again after reload", lambda: len(sent) > after_reload or errors)
        require(not errors, "traffic producer failed through reload")
    finally:
        stop.set()
        worker.join(timeout=15)
    require(not worker.is_alive() and not errors, "reload producer failed or did not stop")
    added = s.subscribe("B3", "new/data", "added-rule")
    s.publish("B1", "new/data", ["proof"])
    added.count(1)
    added.exact([("new/data", b"added:proof")])
    queued.count(6, timeout=20)
    queued.exact(transcript("queued/data", range(1, 7)))
    live.exact(transcript("live/data", sent))
    report = rule_counts(s, {("B1", "B2", "queued/data"): (6, 6, 0),
                            ("B1", "B3", "live/data"): (len(sent), len(sent), 0),
                            ("B1", "B3", "new/data"): (1, 1, 0)})
    require(any(row["label"]["topic"] == "queued/data" and
                row["since_boot"]["throttled_delayed"] > 0 for row in report["rules"]),
            "burst did not exercise the paced queue")
    # With every input accounted for and no more queued-route publications, zero
    # is a terminal state, unlike a transient full-depth observation during drain.
    wait_for("paced queue fully drained", lambda: s.depth("B2") == 0)
    require(s.connects("B1") == before == 1, "unchanged ingress session reconnected")
    for broker in ("B1", "B2", "B3"):
        require(s.connects(broker) == 1, f"{broker} session reconnected")
        connections = [line for line in broker_log(s, broker).splitlines()
                       if "New client connected" in line and " as mqttxc-" in line]
        require(len(connections) == 1, f"{broker} broker saw unchanged session reconnect")
    # Subscriber timestamps use the host's wall clock. Only deliveries after the
    # observed reload ACK belong wholly to the new policy; pre-reload delivery is legal.
    times = [row[0] for row in queued.rows if row[0] >= reload_observed]
    # New bucket capacity=1, refill=0.5/s. Larger elapsed time loosens the bound;
    # 30ms covers subscriber timestamps/transport (same convention as T3).
    for left in range(len(times)):
        for right in range(left, len(times)):
            require(right - left + 1 <= 1 + 0.5 * (times[right] - times[left] + 0.030),
                    "reloaded tighter throttle violated its token-bucket envelope")
    print(f"T11: SIGHUP during {len(sent)} live deliveries; added rule active; all sessions connects=1; six paced deliveries in order; depth=0; new 1/2s throttle envelope holds ({len(times)} post-reload deliveries); no connection broken")

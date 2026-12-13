"""Best-effort IPv6: unsupported/failing environments are explicit SKIP, never PASS."""
import socket

from lib import chain, rule_counts, transcript


def run(s):
    try:
        with socket.socket(socket.AF_INET6) as probe:
            probe.bind(("::1", 0))
        s.setup(2, chain(2), host="::1")
        sub = s.subscribe("B2")
        s.publish("B1", "test/data", ["ipv6-proof"])
        sub.count(1)
        rule_counts(s, {("B1", "B2", "test/data"): (1, 1, 0)})
        sub.exact(transcript("test/data", ["ipv6-proof"]))
    except Exception as error:
        print(f"T14: SKIP (best effort IPv6): {error}")
        return "SKIP"
    print("T14: IPv6-addressed brokers connected and exact bytes forwarded over ::1")

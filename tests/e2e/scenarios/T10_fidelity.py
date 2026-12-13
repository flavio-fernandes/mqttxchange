"""Topic rewriting preserves retained replay and all three MQTT QoS levels."""
from fixtures import publish_one
from lib import require, rule_counts


def run(s):
    s.setup(2, [{"in": "B1", "out": "B2", "topic": "home/#", "topic_prefix": "site1/"}])
    publish_one(s, "B1", "home/x", "retained", retain=True)
    rule_counts(s, {("B1", "B2", "home/#"): (1, 1, 0)})
    # A newly connected subscriber, no republish, proves retained storage at B2.
    sub = s.subscribe("B2", "site1/home/#", "qos-and-retain", qos=2)
    sub.count(1)
    expected = [("site1/home/x", b"retained")]
    sub.exact(expected)
    require(sub.wire == [(1, 1)], "fresh replay did not retain QoS1/retain=true")
    for qos in (0, 1, 2):
        topic = f"home/qos{qos}"
        publish_one(s, "B1", topic, f"qos-{qos}", qos=qos)
        sub.count(qos + 2)
        expected.append(("site1/" + topic, f"qos-{qos}".encode()))
        sub.exact(expected)
        require(sub.wire[-1] == (qos, 0), f"QoS {qos} or retain fidelity lost: {sub.wire[-1]}")
    rule_counts(s, {("B1", "B2", "home/#"): (4, 4, 0)})
    sub.no_extra()
    print("T10: fresh site1/home/x retained replay; subscriber wire QoS exactly 0,1,2; exact topics and payloads")

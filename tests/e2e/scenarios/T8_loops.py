"""Four invalid graphs must fail offline --check with the loop diagnostic."""
import json

from fixtures import cli, write_brokers
from lib import require, write_fixture


def run(s):
    normal = [{"name": f"B{i}", "host": f"b{i}.invalid"} for i in (1, 2, 3)]
    alias = [{"name": name, "host": "alias.invalid"} for name in ("B1", "B2")]
    def edge(a, b, **extra):
        return {"in": a, "out": b, "topic": "#", **extra}
    cases = [
        ("self", normal, [edge("B1", "B1")], "immediate self-loop"),
        ("alias", alias, [edge("B1", "B2"), edge("B2", "B1")], "immediate self-loop"),
        ("three-hop", normal, [edge("B1", "B2"), edge("B2", "B3"), edge("B3", "B1")], "topic-compatible cycle"),
        ("growing", normal, [edge("B1", "B2", topic_prefix="again/"), edge("B2", "B1")], "growing # cycle"),
    ]
    for name, entries, rules, diagnostic in cases:
        write_brokers(s, {"brokers": entries})
        write_fixture(s.directory / "rules.yaml", json.dumps({"rules": rules}), 0o644)
        result = cli(s, "--check")
        text = result.stdout + result.stderr
        require(result.returncode != 0 and diagnostic in text and "rules.yaml" in text,
                f"{name}: missing source-located loop rejection: {text}")
        (s.directory / f"{name}-check.log").write_text(text)
        print(f"T8 {name}: --check rejected with {diagnostic}")

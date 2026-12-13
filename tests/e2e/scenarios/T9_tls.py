"""A real server-TLS -> mutual-TLS hop, and classified wrong-root rejection."""
from fixtures import brokers, cli, tls_material, write_brokers
from lib import chain, require, rule_counts, transcript


def run(s):
    tls_material(s)
    s.setup(2, chain(2), tls={"B1": False, "B2": True})
    sub = s.subscribe("B2")
    s.publish("B1", "test/data", ["tls-proof"])
    sub.count(1)
    rule_counts(s, {("B1", "B2", "test/data"): (1, 1, 0)})
    sub.exact(transcript("test/data", ["tls-proof"]))
    valid = cli(s, "--probe")
    require(valid.returncode == 0 and "probe: 2/2 brokers reachable" in valid.stdout,
            "generated CA/client identity did not authenticate both TLS brokers")
    config = brokers(s)
    config["brokers"][0]["tls"]["ca_file"] = str(s.directory / "wrong-ca.pem")
    write_brokers(s, config)
    wrong = cli(s, "--probe")
    require(wrong.returncode != 0, "wrong CA accepted")
    line = next((row for row in wrong.stdout.splitlines() if row.startswith("probe broker=B1 ")), "")
    require("result=tls-failure" in line and "reason=" in line and "timeout" not in line,
            f"wrong CA not a classified TLS error: {line}")
    # No-cert control proves the second broker actually requires mutual TLS.
    config["brokers"][0]["tls"]["ca_file"] = str(s.directory / "ca.pem")
    del config["brokers"][1]["tls"]["client_cert"]
    del config["brokers"][1]["tls"]["client_key"]
    write_brokers(s, config)
    missing = cli(s, "--probe")
    line = next((row for row in missing.stdout.splitlines() if row.startswith("probe broker=B2 ")), "")
    require(missing.returncode != 0 and "result=tls-failure" in line and "timeout" not in line,
            f"mutual TLS accepted missing identity or misclassified it: {line}")
    print("T9: server TLS and mutual TLS forwarded exact bytes; wrong CA and missing client certificate = tls-failure, not timeout")

# Architecture

The binary is a thin CLI/exit-code boundary. `cli` discovers configuration and runs
an offline check. `config` owns snapshots and positioned diagnostics; `brokers`,
`rules` and `tls` declare strict Serde schemas; `duration` and `throttle` implement
pure grammars; `secret` provides zeroizing, non-serializable credential ownership;
`resolve` resolves scalar indirection before deserialization and preserves source
coordinates; `validate` enforces schema types and semantic constraints. There is
no MQTT runtime, routing, topic matching or graph-cycle search in this phase.

## YAML choice

Use `yaml_serde` 0.10.7, maintained by The YAML Organization. Registry release
metadata supplied during review records its release on 2026-08-18, versus
`serde_norway` 0.9.42 on 2024-12-21 and `serde_yaml_ng` 0.10.0 on 2024-05-26.
The deprecated `serde_yaml` is excluded. The executable backend-contract test
feeds an unknown broker field and asserts rejection and its exact line/column;
it separately asserts positioned errors for malformed YAML. These tests, rather
than an API compatibility assumption, gate the choice.

`yaml_serde::Value` is the authoritative parsed representation and deserializes
into strict types after one scalar resolution walk. A `yaml-rust2` marked event
stream supplies original source coordinates, because `Value` alone loses them.
Positions cover block and flow syntax; an alias points to its use site (nested
alias fields fall back to that coordinate). A shape check prevents Serde string
coercion and gives safe, field-specific errors without quoting credential values.
Resolved numeric/boolean fields are interpreted by field type, while string
fields stay strings; indirection cannot inject collections or recurse. Diagnostics
never quote YAML parser errors, which could contain secrets. Credential collections
are rejected before traversal so their keys cannot leak through diagnostic paths;
the generated-secret regression was demonstrated failing before this guard.

Credentials use `Zeroizing<String>` ownership. Source YAML is also zeroized after
parsing; no promise is made that a general-purpose YAML parser erases all its
transient allocations. File permissions are checked on the opened file descriptor,
including effective-UID ownership for credentials. Unix supports these checks;
other platforms fail closed for file indirection. TLS checks here are readability
checks only, not certificate validation or broker reachability.

Configuration checks are one-shot, so lifecycle/warning events cannot repeat
within a check. The runtime counters defined for rules and sessions have no
applicable events yet and are intentionally not invented here.

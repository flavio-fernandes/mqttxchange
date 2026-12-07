---
name: Bug report
about: Something behaves differently from how it is documented
labels: bug
---

**What happened, and what you expected instead**

**Your configuration** — with credentials and real hostnames removed. `${VAR}` and `file:` values
can stay as they are; please don't paste a resolved secret.

```yaml
# brokers.yaml
```

```yaml
# rules.yaml
```

**What `mqttxchange --check` and `mqttxchange explain --topic <the topic>` say**

```
```

**Logs** at `--log-level debug` around the problem, trimmed to the relevant lines.

```
```

**Version and platform** — `mqttxchange --version`, how you installed it (binary, container,
built from source), and the OS. If it is a container, the engine and version.

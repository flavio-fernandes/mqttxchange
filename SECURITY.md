# Security policy

## Reporting a vulnerability

Please **don't** open a public issue for a security problem.

Use GitHub's private vulnerability reporting on this repository
(**Security → Report a vulnerability**), which opens a private channel with the maintainer.

Please include what you were running, what you observed, and the smallest configuration that
reproduces it. If a configuration file is part of the report, redact credentials before sending it.

You'll get an acknowledgement as soon as it's seen. This is a personal project, so there is no
formal response-time commitment — but security reports go to the front of the queue.

## Scope notes

Things that are **not** vulnerabilities in this project, though reports are still welcome as
ordinary issues:

- a broker accepting weak credentials, or a broker's own TLS configuration
- `insecure_skip_verify: true` disabling certificate verification — that is its documented
  purpose, and it logs a warning on every reconnect
- messages dropped by a configured `throttle` and `queue`: shedding the oldest is the documented
  behaviour, not data loss by accident

Things that very much **are** in scope: a credential appearing in logs, in `status` or metrics
output, or in an error message; the status socket answering a peer it shouldn't; a crash or
unbounded memory growth triggered by remote input such as a malformed packet or a topic flood.

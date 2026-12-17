# Secret-file layout

This directory is a shape example, **not a credential store**:

```text
examples/secrets/
  README.md
  cloud.pw.placeholder     # obvious marker only; not a usable credential
```

The deployed layout for `password: file:/run/secrets/cloud.pw` is:

```text
/run/secrets/
  cloud.pw                 # raw secret, owned by the service UID, mode 0600 or 0400
```

Do not copy the placeholder into production. Provision your actual value privately
using the [three-command recipe](../../CONFIGURATION.md#create-a-secret-file). The `.pw`
file contains only the raw UTF-8 secret: no quotes, no `key=value`, no YAML. One
trailing LF or CRLF is stripped; other whitespace is preserved. Substitution is
not recursive: putting `${MQTTX_CLOUD_PW}` inside the file would use those literal
characters, not read that environment variable.

Every `file:` target must be regular and not world-writable. Credential targets
(`username` and `password`) additionally require exactly 0600 or 0400 and ownership
by the effective running user. A 0644 credential fails even in a private directory.
The [configuration reference](../../CONFIGURATION.md#sources-and-secrets) lists
exact diagnostics and the successful and failed `--check` output.

For systemd's `${VARIABLE}` route, an `EnvironmentFile=` instead contains
assignments and must be protected separately. For containers, explicitly mount
with the service UID and mode 0600 at `/run/secrets/cloud.pw`; default 0444 secret
mounts do not pass. Both delivery recipes are in the configuration reference.

Actual `*.pw` files remain ignored by the repository's `.gitignore`; the tracked
`.pw.placeholder` suffix deliberately does not end in `.pw`. Never commit a real
credential, including a generated test password. `scripts/check-secrets.sh` creates
random test values only in a private temporary directory and removes them on exit.

# Public-tree hygiene

CI runs `.github/scripts/test_hygiene.py`, then `.github/scripts/hygiene.py` with
Python 3's standard library. The detector scans **every Git-tracked working-tree
file**, including binary files; it does not scan ignored build output, untracked
files, Git history or external symlink targets. Symlink text is checked instead.
Read failures fail closed. Diagnostics show path, line and category, never a match.

Checks cover:

- RFC 1918 IPv4 and carrier-grade NAT IPv4 (including both boundary addresses).
- Hostnames ending in private/local DNS suffixes: `lan`, `local`, `internal`,
  `home`, `corp`, `home.arpa`, and Tailscale's `ts.net`.
- PEM private-key headers, including RSA, EC, OpenSSH and encrypted keys.
- GitHub tokens, AWS access-key IDs, Slack tokens, OpenAI-style keys, Google API
  keys and JWT-shaped tokens.
- Literal assignments to password/secret/token/API-key/access-key fields
  (including prefixed environment names) with values of at least 12 characters,
  and URL user/password credentials.

## Deliberate exclusions

There are **no excluded files or directories**. Runtime tests assemble synthetic
canaries so the test source does not contain the leaks it is intended to catch.

- RFC 5737 documentation addresses, loopback addresses, `localhost`, and
  `*.invalid` examples are safe; they are not private deployment addresses.
- `file:` references and `${...}` environment references do not contain a
  credential value. Short test literals, types and prose are not classified as
  credentials just because the word "password" appears nearby.
- These exact literal placeholders are permitted in assignments:
  `example-password`, `placeholder-password`, `your-password-here`, and
  `change-me-please`. They are not suitable deployment passwords.
- Registry checksums and arbitrary long identifiers are not considered secrets
  solely because they have high entropy. That would flag lockfiles and valid
  test data, while still failing to establish whether they are credentials.

This is a preventive tripwire, not a universal secret classifier. It cannot infer
that an arbitrary single-label hostname or public DNS name is private, recognize
every provider's token format, or identify every short password. Encoded/obfuscated
secrets also need review. Do not use a passing scan as permission to publish
credentials. If a secret is committed, revoke it; removing it from the current
tree does not remove it from history.

The tests exercise network boundaries, safe examples, each detector category,
and the actual CLI against a temporary Git repository: clean → planted → cleaned,
with an explicit check that the offending value is absent from diagnostics.

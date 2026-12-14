# Lifecycle test synchronization

`lifecycle.rs` uses named state predicates with a 30-second failure guard. The
5ms drive slice only releases the mutable runtime borrow for inspection; an
elapsed slice is never evidence of readiness. Every early `Runtime::run` return
panics with the wait name and the actual result. Deadline failures include broker
readiness, counters and queue identities.

Startup/reload waits require subscription readiness (including SUBACK), delivery
waits require the peer's complete packet plus router admission accounting, and
signal tests wait for status or a new log effect before sending the next signal.
The peer retains an in-progress packet read while processing outbound commands,
so a command cannot discard a partially consumed header or body. Child processes
are killed and reaped on assertion failure as well as on success.

Queue-preservation fixtures use an hour-long refill interval (two hours after a
policy change), far outside their bounded waits, rather than racing a five-second
refill. These tests cover initial tokens, policy inheritance, queue identities and
drain accounting, not refill speed; limiter tests cover the refill algorithm.
Watchdog checks use the cumulative tick envelope from before process startup,
with 30ms slack, not spacing between reads of potentially queued notifications.
Load increases elapsed time and loosens that bound.

## Regressions

- `drive_waits_for_delayed_connack` injects a 200ms CONNACK delay, deliberately
  beyond the old 80ms window, then requires actual subscription readiness.
- `drive_reports_actual_early_exit` runs a shutdown runtime with its transports
  removed. The real `RouterError::Transports` must appear in the panic, including
  expected and actual transport counts; a generic assertion does not pass.

Normal verification: `scripts/ci-local.sh all`.
To see the diagnostic: `cargo test --locked --all-features --test lifecycle
 drive_reports_actual_early_exit -- --nocapture` (one shell command).

Run `python3 tests/check-lifecycle-waits.py` in the Rust build container for red
proof. It archives HEAD into a disposable fixture, restores the original helper
body under the new call signature, and requires both regression tests to fail for
the intended reasons. It never edits the source checkout; its separate
`target/lifecycle-red` avoids stale green test executables. Full red output is in
`target/ci-local/lifecycle-red.log`. This is a controlled regression demonstration,
not a reproduction of the unrecorded historical runtime error.

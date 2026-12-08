//! Optional `sd_notify`, with no socket operations when `NOTIFY_SOCKET` is absent.
use std::time::Duration;

/// Best-effort service-manager notifier. Errors disable notification after one
/// warning rather than turning a missing supervisor into a bridge failure.
#[derive(Default)]
pub struct Notifier {
    #[cfg(target_os = "linux")]
    target: Option<std::os::unix::net::SocketAddr>,
    #[cfg(target_os = "linux")]
    socket: Option<std::os::unix::net::UnixDatagram>,
    watchdog: Option<Duration>,
}
impl Notifier {
    /// Read only the systemd notification variables. `WATCHDOG_PID`, when set,
    /// must match this process; the period is half `WATCHDOG_USEC`.
    #[must_use]
    pub fn from_env() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::configured(
                std::env::var_os("NOTIFY_SOCKET"),
                std::env::var("WATCHDOG_USEC").ok().as_deref(),
                std::env::var("WATCHDOG_PID").ok().as_deref(),
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::default()
        }
    }
    /// Half the supervisor watchdog interval, absent when disabled.
    #[must_use]
    pub fn watchdog_interval(&self) -> Option<Duration> {
        self.watchdog
    }
    /// Send one notification without blocking. Disabled notification is a no-op.
    pub fn send(&mut self, message: &str) {
        #[cfg(target_os = "linux")]
        if self
            .send_with(message, std::os::unix::net::UnixDatagram::unbound)
            .is_err()
        {
            tracing::warn!("sd_notify failed; notifications disabled");
            self.target = None;
            self.socket = None;
            self.watchdog = None;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = message;
    }
    #[cfg(target_os = "linux")]
    fn configured(
        socket: Option<std::ffi::OsString>,
        usec: Option<&str>,
        pid: Option<&str>,
    ) -> Self {
        use std::os::{
            linux::net::SocketAddrExt,
            unix::{ffi::OsStrExt, net::SocketAddr},
        };
        let Some(socket) = socket else {
            return Self::default();
        };
        let bytes = socket.as_bytes();
        let address = if bytes.first() == Some(&b'@') {
            SocketAddr::from_abstract_name(&bytes[1..])
        } else {
            SocketAddr::from_pathname(socket)
        };
        let Ok(target) = address else {
            tracing::warn!("invalid NOTIFY_SOCKET; notifications disabled");
            return Self::default();
        };
        let watchdog = usec
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .filter(|_| pid.is_none_or(|p| p.parse::<u32>().ok() == Some(std::process::id())))
            .map(|n| Duration::from_micros((n / 2).max(1)));
        Self {
            target: Some(target),
            socket: None,
            watchdog,
        }
    }
    #[cfg(target_os = "linux")]
    fn send_with(
        &mut self,
        message: &str,
        open: impl FnOnce() -> std::io::Result<std::os::unix::net::UnixDatagram>,
    ) -> std::io::Result<()> {
        let Some(target) = &self.target else {
            return Ok(());
        };
        if self.socket.is_none() {
            let socket = open()?;
            socket.set_nonblocking(true)?;
            self.socket = Some(socket);
        }
        if let Some(socket) = &self.socket {
            socket.send_to_addr(message.as_bytes(), target)?;
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    #[test]
    fn absent_notify_socket_never_opens_socket_even_with_watchdog() {
        let mut notifier = Notifier::configured(None, Some("1000000"), None);
        assert_eq!(notifier.watchdog_interval(), None);
        notifier
            .send_with("READY=1", || panic!("must not attempt socket creation"))
            .unwrap();
    }
    #[test]
    fn sends_real_datagrams_and_halves_only_our_watchdog() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("notify.sock");
        let receiver = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut notifier = Notifier::configured(Some(path.into_os_string()), Some("1000000"), None);
        assert_eq!(
            notifier.watchdog_interval(),
            Some(Duration::from_millis(500))
        );
        for message in ["READY=1", "STATUS=0/2 brokers connected", "WATCHDOG=1"] {
            notifier.send(message);
            let mut bytes = [0; 128];
            let n = receiver.recv(&mut bytes).unwrap();
            assert_eq!(&bytes[..n], message.as_bytes());
        }
        let other = Notifier::configured(Some("/unused".into()), Some("1000000"), Some("0"));
        assert_eq!(other.watchdog_interval(), None);
    }
}

//! Filesystem-authorized, bounded, read-only Unix transport; never a TCP listener.
use super::{
    By, Error, Options, Report,
    file::{MAX_SNAPSHOT, decode},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::{Semaphore, mpsc, oneshot},
    task::{JoinHandle, JoinSet},
};
const LIMIT: usize = 128;
const TIMEOUT: Duration = Duration::from_secs(2);
const CONNECTIONS: usize = 16;
/// A bounded request for a fresh view from the routing task.
pub struct Query(oneshot::Sender<Report>);
impl Query {
    /// Reply with a consistent view; disconnected readers are simply discarded.
    pub fn answer(self, report: Report) {
        let _ = self.0.send(report);
    }
}
/// Socket lifetime owner; dropping aborts the accept loop and its child tasks.
pub struct Server {
    task: JoinHandle<()>,
    path: PathBuf,
    dev: u64,
    ino: u64,
    requests: mpsc::Receiver<Query>,
}
impl Server {
    /// Bind only a safe filesystem path, replacing only a confirmed stale socket.
    /// # Errors
    /// Unsafe directory, active listener, invalid path, ownership or I/O failure.
    pub async fn bind(options: &Options) -> Result<Self, Error> {
        let path = &options.status_socket;
        if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
            return Err(Error::Policy("expected an absolute filesystem socket path"));
        }
        let parent = path
            .parent()
            .ok_or(Error::Policy("missing socket directory"))?;
        if !parent.exists() {
            fs::DirBuilder::new().mode(0o750).create(parent)?;
        }
        let metadata = fs::symlink_metadata(parent)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o002 != 0 {
            return Err(Error::Policy(
                "socket directory must be a non-world-writable directory, not a symlink",
            ));
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.file_type().is_socket() {
                    return Err(Error::Policy("existing path is not a socket"));
                }
                match tokio::time::timeout(TIMEOUT, UnixStream::connect(path)).await {
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                        let current = fs::symlink_metadata(path)?;
                        if current.dev() != meta.dev() || current.ino() != meta.ino() {
                            return Err(Error::Policy("socket changed during stale check"));
                        }
                        fs::remove_file(path)?;
                    }
                    _ => {
                        return Err(Error::Policy(
                            "socket is listening or cannot be confirmed stale",
                        ));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        if let Some(gid) = options.status_group {
            std::os::unix::fs::chown(path, None, Some(gid))?;
        }
        let metadata = fs::symlink_metadata(path)?;
        let (send, requests) = mpsc::channel(CONNECTIONS);
        let uid = options.status_peer_uid;
        let gid = options.status_peer_group;
        let task = tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(CONNECTIONS));
            let mut children = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let Ok(peer) = stream.peer_cred() else { continue };
                        tracing::debug!(uid = peer.uid(), gid = peer.gid(), "status socket peer checked");
                        if uid.is_some_and(|v| v != peer.uid()) || gid.is_some_and(|v| v != peer.gid()) { continue; }
                        let Ok(permit) = permits.clone().try_acquire_owned() else { continue };
                        let send = send.clone();
                        children.spawn(async move { let _permit = permit; let _ = tokio::time::timeout(TIMEOUT, handle(stream, send)).await; });
                    }
                    _ = children.join_next(), if !children.is_empty() => {},
                }
            }
        });
        Ok(Self {
            task,
            path: path.clone(),
            dev: metadata.dev(),
            ino: metadata.ino(),
            requests,
        })
    }
    /// Receive a validated read request. The routing owner supplies its current view.
    pub async fn next(&mut self) -> Option<Query> {
        self.requests.recv().await
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.dev() == self.dev && m.ino() == self.ino)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
async fn handle(mut stream: UnixStream, send: mpsc::Sender<Query>) -> Result<(), Error> {
    let mut bytes = Vec::with_capacity(LIMIT);
    loop {
        let byte = stream.read_u8().await?;
        if byte == b'\n' {
            break;
        }
        if bytes.len() == LIMIT {
            stream.write_all(b"ERR request too large\n").await?;
            // Send EOF before closing with unread input, otherwise Unix sockets
            // can reset the reader and discard its buffered error response.
            stream.shutdown().await?;
            for _ in 0..LIMIT {
                if stream.read_u8().await? == b'\n' {
                    break;
                }
            }
            return Ok(());
        }
        bytes.push(byte);
    }
    let by = match bytes.as_slice() {
        b"version" => {
            stream
                .write_all(concat!(env!("CARGO_PKG_VERSION"), "\n").as_bytes())
                .await?;
            return Ok(());
        }
        b"status" => None,
        b"status --by rule" => Some(By::Rule),
        b"status --by broker" => Some(By::Broker),
        b"status --by session" => Some(By::Session),
        _ => {
            stream
                .write_all(b"ERR read-only protocol: unknown verb\n")
                .await?;
            return Ok(());
        }
    };
    let (reply, receive) = oneshot::channel();
    send.send(Query(reply))
        .await
        .map_err(|_| Error::Policy("routing owner stopped"))?;
    let report = receive
        .await
        .map_err(|_| Error::Policy("routing owner stopped"))?;
    let text = match by {
        Some(by) => report.render(by, false, false, false)?,
        None => report.wire()?,
    };
    if text.len() as u64 > MAX_SNAPSHOT {
        return Err(Error::Snapshot);
    }
    stream.write_all(text.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}
/// Fetch a bounded complete report within a single deadline.
/// # Errors
/// Socket connection, timeout, protocol or parse failure.
pub async fn fetch(path: &Path) -> Result<Report, Error> {
    tokio::time::timeout(TIMEOUT, async {
        let mut stream = UnixStream::connect(path).await?;
        stream.write_all(b"status\n").await?;
        let mut bytes = Vec::new();
        stream
            .take(MAX_SNAPSHOT + 1)
            .read_to_end(&mut bytes)
            .await?;
        decode(&bytes)
    })
    .await
    .map_err(|_| Error::Policy("socket timed out"))?
}

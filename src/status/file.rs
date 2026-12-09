//! Bounded, strict persistence with an atomic durable replacement.
use super::{Error, Report};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
/// Maximum snapshot and socket response bytes (16 MiB).
pub(crate) const MAX_SNAPSHOT: u64 = 16 * 1024 * 1024;

/// Read a supported complete snapshot. Missing data is a normal first boot;
/// corrupt data is warned about without printing its potentially sensitive bytes.
/// # Errors
/// A file exists but cannot be opened/read.
pub fn load(path: &Path) -> Result<Option<Report>, Error> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT + 1).read_to_end(&mut bytes)?;
    match decode(&bytes) {
        Ok(report) => Ok(Some(report)),
        Err(_) => {
            tracing::warn!("status snapshot corrupt, truncated, oversized or unsupported; ignored");
            Ok(None)
        }
    }
}
pub(crate) fn decode(bytes: &[u8]) -> Result<Report, Error> {
    if bytes.len() as u64 > MAX_SNAPSHOT {
        return Err(Error::Snapshot);
    }
    let report: Report = yaml_serde::from_slice(bytes).map_err(|_| Error::Snapshot)?;
    let rules: std::collections::BTreeSet<_> =
        report.rules.iter().map(|r| &r.label.identity).collect();
    let sessions: std::collections::BTreeSet<_> =
        report.sessions.iter().map(|s| &s.identity).collect();
    if report.schema != 1
        || !report.complete
        || rules.len() != report.rules.len()
        || sessions.len() != report.sessions.len()
    {
        return Err(Error::Snapshot);
    }
    Ok(report)
}
/// Write a private, exclusive temporary file, sync it, rename and sync its directory.
/// # Errors
/// Serialization, size limit, or filesystem failure; the previous snapshot stays valid.
pub fn save(path: &Path, report: &Report) -> Result<(), Error> {
    let text = yaml_serde::to_string(report).map_err(|_| Error::Snapshot)?;
    if text.len() as u64 > MAX_SNAPSHOT {
        return Err(Error::Snapshot);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = parent.join(format!(".mqttx-status-{:032x}.tmp", rand::random::<u128>()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        File::open(parent)?.sync_all()?;
        Ok::<(), std::io::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(Error::from)
}

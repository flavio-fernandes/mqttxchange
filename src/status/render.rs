//! Human and JSON views share the same rows and saturating totals.
use super::{By, Error, Report, now};
use std::fmt::Write;
use yaml_serde::Value;
impl Report {
    /// Render a table or JSON; snapshot provenance and age are always explicit.
    /// # Errors
    /// A serializable view cannot be represented.
    pub fn render(
        &self,
        by: By,
        totals_only: bool,
        json: bool,
        snapshot: bool,
    ) -> Result<String, Error> {
        let age = now().saturating_sub(self.captured_at) / 1000;
        let rows = self.grouped(by);
        let (live, all) = self.totals();
        if json {
            let mut value = yaml_serde::to_value(self).map_err(|_| Error::Snapshot)?;
            let map = value.as_mapping_mut().ok_or(Error::Snapshot)?;
            map.insert(
                Value::String("source".into()),
                Value::String(if snapshot { "snapshot" } else { "live" }.into()),
            );
            map.insert(
                Value::String("age_seconds".into()),
                Value::Number(age.into()),
            );
            map.insert(
                Value::String("rows".into()),
                yaml_serde::to_value(if totals_only { vec![] } else { rows })
                    .map_err(|_| Error::Snapshot)?,
            );
            map.insert(
                Value::String("total_since_boot".into()),
                yaml_serde::to_value(&live).map_err(|_| Error::Snapshot)?,
            );
            map.insert(
                Value::String("total_all_time".into()),
                yaml_serde::to_value(&all).map_err(|_| Error::Snapshot)?,
            );
            if totals_only {
                map.remove(Value::String("rules".into()));
                map.remove(Value::String("sessions".into()));
            }
            return Ok(format!("{}\n", json_value(&value)?));
        }
        let connected = self
            .sessions
            .iter()
            .filter(|s| !s.removed && s.since_boot.connected_since.is_some())
            .count();
        let active = self.sessions.iter().filter(|s| !s.removed).count();
        let mut text = format!(
            "mqttxchange {}  up {}s  sessions {connected}/{active} connected  config loaded {} (Unix ms)\nsource: {}  age: {age}s\ncolumns: since boot / all time (SIGUSR2 restarts live interval)\nRULE  IN -> OUT  TOPIC  STATE  MATCHED  FORWARDED  THROTTLED  DROPPED  ERRORS\n",
            env!("CARGO_PKG_VERSION"),
            self.captured_at.saturating_sub(self.boot_at) / 1000,
            self.config_loaded_at,
            if snapshot {
                "SNAPSHOT (socket unreachable; not live)"
            } else {
                "live"
            }
        );
        if !totals_only {
            for (i, row) in rows.iter().enumerate() {
                let a = &row.since_boot;
                let b = &row.all_time;
                let _ = writeln!(
                    text,
                    "[{i}] {:?} -> {:?} {:?} {}  {}/{}  {}/{}  {}/{}  {}/{}  {}/{}",
                    row.label.input,
                    row.label.output,
                    row.label.topic,
                    row.label.state,
                    a.matched,
                    b.matched,
                    a.forwarded,
                    b.forwarded,
                    a.throttled_delayed,
                    b.throttled_delayed,
                    a.dropped_queue_full,
                    b.dropped_queue_full,
                    a.publish_errors,
                    b.publish_errors
                );
            }
        }
        let _ = writeln!(
            text,
            "TOTAL  {}/{}  {}/{}  {}/{}  {}/{}  {}/{}",
            live.matched,
            all.matched,
            live.forwarded,
            all.forwarded,
            live.throttled_delayed,
            all.throttled_delayed,
            live.dropped_queue_full,
            all.dropped_queue_full,
            live.publish_errors,
            all.publish_errors
        );
        let _ = writeln!(
            text,
            "last forwarded: {:?}; last drop: {:?} (Unix ms); retired rows included",
            all.last_forwarded_at, all.last_drop_at
        );
        Ok(text)
    }
    pub(crate) fn wire(&self) -> Result<String, Error> {
        json_value(&yaml_serde::to_value(self).map_err(|_| Error::Snapshot)?)
    }
}
// Reuse serde's typed representation, not hand-maintained counter field lists.
fn json_value(value: &Value) -> Result<String, Error> {
    Ok(match value {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::Number(v) => v.to_string(),
        Value::String(v) => quote(v),
        Value::Sequence(v) => format!(
            "[{}]",
            v.iter()
                .map(json_value)
                .collect::<Result<Vec<_>, _>>()?
                .join(",")
        ),
        Value::Mapping(v) => format!(
            "{{{}}}",
            v.iter()
                .map(|(k, v)| Ok(format!(
                    "{}:{}",
                    quote(k.as_str().ok_or(Error::Snapshot)?),
                    json_value(v)?
                )))
                .collect::<Result<Vec<_>, Error>>()?
                .join(",")
        ),
        Value::Tagged(_) => return Err(Error::Snapshot),
    })
}
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

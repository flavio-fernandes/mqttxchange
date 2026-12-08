//! Strict offline loading, provenance, diagnostics and validated configuration snapshots.
pub mod brokers;
pub mod duration;
pub mod loopcheck;
pub mod plan;
pub mod resolve;
pub mod rules;
pub mod secret;
pub mod throttle;
pub mod tls;
pub mod validate;

use brokers::Broker;
use resolve::{Document, Origin};
use rules::Rule;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// A fatal configuration diagnostic. Coordinates always refer to the original file.
#[derive(Debug, thiserror::Error)]
#[error("{file}:{line}:{column}: {field}: {message} (source: {source_form})")]
pub struct ConfigError {
    file: String,
    line: usize,
    column: usize,
    field: String,
    message: String,
    source_form: String,
}

impl ConfigError {
    pub(crate) fn at(
        file: &Path,
        field: &str,
        origin: &Origin,
        message: impl Into<String>,
    ) -> Self {
        Self {
            file: file.display().to_string(),
            line: origin.line,
            column: origin.column,
            field: field.to_owned(),
            message: message.into(),
            source_form: origin.source.to_string(),
        }
    }
}

/// Per-document source information, suitable for check output without secret values.
#[derive(Debug, Clone)]
pub struct Provenance {
    /// Configuration path.
    pub file: PathBuf,
    /// Scalar paths mapped to original positions and source forms.
    pub fields: BTreeMap<String, Origin>,
}

/// Immutable configuration ready for a later runtime/session planning layer.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Named brokers in declaration order.
    pub brokers: Vec<Broker>,
    /// Forwarding rules in declaration order.
    pub rules: Vec<Rule>,
    /// Non-fatal, positioned diagnostics.
    pub warnings: Vec<String>,
    /// Scalar provenance for both documents.
    pub provenance: Vec<Provenance>,
}

impl Snapshot {
    /// Read both documents using the process environment. Makes no network connections.
    ///
    /// # Errors
    /// Returns the first fatal syntax, resolution, schema or semantic diagnostic.
    pub fn load(brokers: &Path, rules: &Path) -> Result<Self, ConfigError> {
        Self::load_with_env(brokers, rules, &|name| std::env::var(name).ok())
    }

    /// Load with an injected environment reader; tests never mutate the process environment.
    ///
    /// # Errors
    /// Returns the first fatal diagnostic, retaining original positions and provenance.
    pub fn load_with_env(
        brokers: &Path,
        rules: &Path,
        env: &impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        Self::load_with_options(brokers, rules, env, false, loopcheck::Limits::default())
    }

    /// Load with explicit loop policy and work limits, retaining original provenance.
    ///
    /// # Errors
    /// Returns a positioned syntax, resolution, semantic or loop diagnostic.
    pub fn load_with_options(
        brokers: &Path,
        rules: &Path,
        env: &impl Fn(&str) -> Option<String>,
        allow_loops: bool,
        limits: loopcheck::Limits,
    ) -> Result<Self, ConfigError> {
        let mut b = Document::read(brokers, "brokers", env)?;
        let mut r = Document::read(rules, "rules", env)?;
        validate::schema(&b, true)?;
        validate::schema(&r, false)?;
        let broker_paths: Vec<_> = (0..b.sequence()?.len()).map(|i| b.item(i)).collect();
        let rule_paths: Vec<_> = (0..r.sequence()?.len()).map(|i| r.item(i)).collect();
        let brokers = b.decode()?;
        let rules = r.decode()?;
        let mut warnings =
            validate::semantics(&brokers, &rules, &b, &r, &broker_paths, &rule_paths)?;
        let outcome = loopcheck::check(&brokers, &rules, allow_loops, limits).map_err(|error| {
            r.error(
                &format!("{}.topic", rule_paths[error.rule()]),
                error.to_string(),
            )
        })?;
        match outcome {
            loopcheck::Outcome::Incomplete => warnings.push("loop check incomplete: node or step budget exhausted; startup permitted, review graph manually".to_owned()),
            loopcheck::Outcome::Bypassed => warnings.push("LOOP PROTECTION DISABLED by --allow-loops; retained storms and unbounded topic growth are possible".to_owned()),
            loopcheck::Outcome::Complete => {}
        }
        Ok(Self {
            brokers,
            rules,
            warnings,
            provenance: vec![
                Provenance {
                    file: b.path,
                    fields: b.origins,
                },
                Provenance {
                    file: r.path,
                    fields: r.origins,
                },
            ],
        })
    }

    /// Render a deterministic, value-free check report.
    #[must_use]
    pub fn check_report(&self) -> String {
        use std::fmt::Write;
        let mut output = format!(
            "config OK: {} brokers, {} rules\n",
            self.brokers.len(),
            self.rules.len()
        );
        for warning in &self.warnings {
            let _ = writeln!(output, "warning: {warning}");
        }
        for doc in &self.provenance {
            for (field, origin) in &doc.fields {
                if !field.is_empty() {
                    let _ = writeln!(
                        output,
                        "{}:{}:{}: {field}: {}",
                        doc.file.display(),
                        origin.line,
                        origin.column,
                        origin.source
                    );
                }
            }
        }
        output
    }
}

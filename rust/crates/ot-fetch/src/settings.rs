//! `settings.toml` (port of the `toml.load("settings.toml")` calls and
//! `utilsPackage/tomlHandler.py`). Same keys as Python, unchanged.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

/// Parsed `settings.toml`. `root` = folder that holds the file; Python resolves
/// all cache paths from the repo root, which is where `settings.toml` lives.
#[derive(Clone, Default)]
pub struct Settings {
    pub path: PathBuf,
    pub root: PathBuf,
    /// `[version] current`
    pub version: Option<String>,
    /// `[settings] EtherScanApiKeys` (also accepts `EtherScanApiKey`)
    pub etherscan_api_keys: Vec<String>,
    /// `[settings] rpcProviders` — debug_traceTransaction capable nodes.
    pub rpc_providers: Vec<String>,
    /// `[settings] ethArchives` — archive nodes for history crawls.
    pub eth_archives: Vec<String>,
    /// `[runtime] LoggingUpperBound`
    pub logging_upper_bound: i64,
    /// `[experiment] trainingSetRatio`
    pub training_set_ratio: f64,
    /// `[settings] evmVersion` (Rust only, optional): fork name like "cancun"/"pectra".
    /// `None` (absent or "auto") = detect per transaction.
    pub evm_version: Option<ot_core::Fork>,
    pub raw: toml::Table,
}

impl std::fmt::Debug for Settings {
    // Never print API keys.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("path", &self.path)
            .field("etherscan_api_keys", &format!("<{} keys>", self.etherscan_api_keys.len()))
            .field("rpc_providers", &self.rpc_providers.len())
            .field("eth_archives", &self.eth_archives.len())
            .field("logging_upper_bound", &self.logging_upper_bound)
            .field("training_set_ratio", &self.training_set_ratio)
            .field("evm_version", &self.evm_version)
            .finish()
    }
}

fn str_list(t: Option<&toml::Value>) -> Vec<String> {
    match t {
        Some(toml::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Some(toml::Value::String(s)) => vec![s.clone()],
        _ => vec![],
    }
}

impl Settings {
    /// Load a `settings.toml` file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let mut s = Self::parse(&text)?;
        s.path = path.to_path_buf();
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        s.root = abs.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        Ok(s)
    }

    /// Parse TOML text (root = current dir).
    pub fn parse(text: &str) -> Result<Self> {
        let raw: toml::Table = text.parse().context("parse settings.toml")?;
        let sec = |n: &str| raw.get(n).and_then(|v| v.as_table());
        let st = sec("settings");
        let get = |k: &str| st.and_then(|t| t.get(k));
        let num = |s: &str, k: &str| sec(s).and_then(|t| t.get(k)).cloned();
        Ok(Self {
            path: PathBuf::from("settings.toml"),
            root: PathBuf::from("."),
            version: sec("version").and_then(|t| t.get("current")).and_then(|v| v.as_str()).map(String::from),
            etherscan_api_keys: {
                let mut k = str_list(get("EtherScanApiKeys"));
                if k.is_empty() { k = str_list(get("EtherScanApiKey")) }
                k
            },
            rpc_providers: str_list(get("rpcProviders")),
            eth_archives: str_list(get("ethArchives")),
            logging_upper_bound: num("runtime", "LoggingUpperBound").and_then(|v| v.as_integer()).unwrap_or(1000),
            training_set_ratio: num("experiment", "trainingSetRatio")
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                .unwrap_or(0.7),
            evm_version: match get("evmVersion").and_then(|v| v.as_str()).map(str::trim) {
                None | Some("") => None,
                Some(v) if v.eq_ignore_ascii_case("auto") => None,
                Some(v) => Some(v.parse().map_err(|e| anyhow!("[settings] evmVersion: {e}"))?),
            },
            raw,
        })
    }

    /// Find `settings.toml`: `$OPENTRACER_SETTINGS`, else the current dir and its parents.
    pub fn find() -> Result<PathBuf> {
        if let Ok(p) = std::env::var("OPENTRACER_SETTINGS") { return Ok(PathBuf::from(p)) }
        let mut d = std::env::current_dir()?;
        loop {
            let p = d.join("settings.toml");
            if p.is_file() { return Ok(p) }
            if !d.pop() { break }
        }
        Err(anyhow!("settings.toml not found in the current directory or its parents (set OPENTRACER_SETTINGS)"))
    }

    /// `find()` + `load()`.
    pub fn discover() -> Result<Self> { Self::load(Self::find()?) }

    /// Python `tomlHandler.changeSettings(category, key, value)`: edit in place, keep formatting/comments.
    pub fn change_settings(&mut self, category: &str, key: &str, value: impl Into<toml_edit::Value>) -> Result<()> {
        let text = std::fs::read_to_string(&self.path)?;
        let mut doc: toml_edit::DocumentMut = text.parse()?;
        if doc.get(category).is_none() { doc[category] = toml_edit::table(); }
        doc[category][key] = toml_edit::value(value.into());
        std::fs::write(&self.path, doc.to_string())?;
        let (p, r) = (self.path.clone(), self.root.clone());
        *self = Self::parse(&doc.to_string())?;
        self.path = p;
        self.root = r;
        Ok(())
    }

    /// Python `changeLoggingUpperBound(value)`.
    pub fn change_logging_upper_bound(&mut self, value: i64) -> Result<()> {
        self.change_settings("runtime", "LoggingUpperBound", value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_keys() {
        let s = Settings::parse(
            "[settings]\nEtherScanApiKeys=[\"a\",\"b\"]\nrpcProviders=[\"http://x\"]\nethArchives=[\"http://y\"]\n[runtime]\nLoggingUpperBound=8\n[experiment]\ntrainingSetRatio=0.5\n",
        )
        .unwrap();
        assert_eq!(s.etherscan_api_keys.len(), 2);
        assert_eq!(s.logging_upper_bound, 8);
        assert_eq!(s.training_set_ratio, 0.5);
        assert!(!format!("{s:?}").contains("\"a\""));
        assert_eq!(s.evm_version, None);
        let s = Settings::parse("[settings]\nevmVersion = \"dencun\"\n").unwrap();
        assert_eq!(s.evm_version, Some(ot_core::Fork::Cancun));
        assert!(Settings::parse("[settings]\nevmVersion = \"auto\"\n").unwrap().evm_version.is_none());
        assert!(Settings::parse("[settings]\nevmVersion = \"nope\"\n").is_err());
    }
}

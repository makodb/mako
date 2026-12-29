use super::{args::*, Failure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub cluster: String,
    pub endpoints: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub format: Format,
}
fn default_timeout() -> u64 {
    10_000
}
impl Profile {
    pub fn validate(&self) -> Result<(), Failure> {
        if self.cluster.is_empty()
            || self.cluster.len() > 256
            || self.cluster.chars().any(char::is_control)
            || self.endpoints.is_empty()
            || self.endpoints.len() > 64
            || !(1..=3_600_000).contains(&self.timeout_ms)
        {
            return Err(Failure::usage(
                "provide a cluster, 1..64 endpoints and a timeout of 1..3600000 ms",
            ));
        }
        for address in &self.endpoints {
            endpoint(address)?;
        }
        Ok(())
    }
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }
}
pub fn endpoint(value: &str) -> Result<(), Failure> {
    // A connection profile may resolve a manager name. No DNS name is
    // accepted for a server published in a membership or registry request.
    if value.len() <= 512
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && value.rsplit_once(':').is_some_and(|(host, port)| {
            !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p != 0)
        })
    {
        Ok(())
    } else {
        Err(Failure::usage(format!("invalid endpoint: {value}")))
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    pub current: Option<String>,
    #[serde(default)]
    pub contexts: BTreeMap<String, Profile>,
}
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Failure> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(Failure::usage("JSON file exceeds 64 KiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| Failure::usage(format!("{}: {e}", path.display())))
}
pub fn path(cli: &Cli) -> Result<PathBuf, Failure> {
    if let Some(path) = &cli.config {
        return Ok(path.clone());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .ok_or_else(|| Failure::usage("set --config or HOME/XDG_CONFIG_HOME"))?;
    Ok(base.join("mako/admin.json"))
}
pub fn load(cli: &Cli) -> Result<Profiles, Failure> {
    let path = path(cli)?;
    if !path.exists() {
        if cli.config.is_some() {
            return Err(Failure::usage(format!(
                "profile file does not exist: {}",
                path.display()
            )));
        }
        return Ok(Profiles::default());
    }
    let file: Profiles = read_json(&path)?;
    for (name, profile) in &file.contexts {
        name_valid(name)?;
        profile.validate()?;
    }
    if file
        .current
        .as_ref()
        .is_some_and(|name| !file.contexts.contains_key(name))
    {
        return Err(Failure::usage("current context does not exist"));
    }
    Ok(file)
}
pub fn resolve(cli: &Cli) -> Result<Profile, Failure> {
    let profiles = load(cli)?;
    let context = cli.context.as_ref().or(profiles.current.as_ref());
    let mut value = match context {
        Some(name) => profiles
            .contexts
            .get(name)
            .cloned()
            .ok_or_else(|| Failure::usage(format!("unknown context: {name}")))?,
        None => Profile {
            cluster: String::new(),
            endpoints: Vec::new(),
            timeout_ms: default_timeout(),
            format: Format::default(),
        },
    };
    if let Some(cluster) = &cli.cluster {
        value.cluster.clone_from(cluster);
    }
    if !cli.endpoints.is_empty() {
        value.endpoints.clone_from(&cli.endpoints);
    }
    if let Some(timeout) = cli.timeout_ms {
        value.timeout_ms = timeout;
    }
    if let Some(format) = cli.format {
        value.format = format;
    }
    value.validate()?;
    Ok(value)
}
pub fn name_valid(name: &str) -> Result<(), Failure> {
    if name.is_empty()
        || name.len() > 128
        || name.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Failure::usage("invalid context name"));
    }
    Ok(())
}
pub fn save(path: &Path, profiles: &Profiles) -> Result<(), Failure> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| {
        serde_json::to_writer_pretty(&mut file, profiles)
            .map_err(|e| Failure::usage(e.to_string()))?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

use std::fmt;
use std::fs;
use std::path::Path;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/hidraw-keepalive.toml";
pub const DEFAULT_SCAN_INTERVAL_MS: u64 = 2000;
pub const MIN_SCAN_INTERVAL_MS: u64 = 250;
pub const MAX_SCAN_INTERVAL_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    UsagePages(Vec<u16>),
    Vendor,
}

impl fmt::Display for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Selection::UsagePages(pages) => {
                let pages = pages
                    .iter()
                    .map(|page| format!("0x{page:04x}"))
                    .collect::<Vec<_>>()
                    .join(",");
                write!(f, "usage_pages[{pages}]")
            }
            Selection::Vendor => write!(f, "vendor"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub selection: Selection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub profiles: Vec<Profile>,
    pub scan_interval_ms: u64,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

pub fn builtin_profiles() -> Vec<Profile> {
    vec![Profile {
        name: "atk-a87-pro".to_string(),
        vid: 0x373b,
        pid: 0x111f,
        selection: Selection::UsagePages(vec![0xff60, 0xff59]),
    }]
}

impl Config {
    pub fn builtin() -> Self {
        Self {
            profiles: builtin_profiles(),
            scan_interval_ms: DEFAULT_SCAN_INTERVAL_MS,
            source: "built-in".to_string(),
        }
    }

    /// Load `/etc/hidraw-keepalive.toml` when it exists, otherwise use built-ins.
    pub fn load_default() -> Result<Self, ConfigError> {
        let path = Path::new(DEFAULT_CONFIG_PATH);
        if path.exists() {
            Self::load_file(path)
        } else {
            Ok(Self::builtin())
        }
    }

    /// Load an explicitly requested config file. A missing file is an error.
    pub fn load_explicit(path: &Path) -> Result<Self, ConfigError> {
        Self::load_file(path)
    }

    pub fn load_file(path: &Path) -> Result<Self, ConfigError> {
        let text = fs::read_to_string(path).map_err(|err| {
            ConfigError::new(format!("cannot read config {}: {err}", path.display()))
        })?;
        Self::parse(&text, path.display().to_string())
    }

    pub fn parse(text: &str, source: impl Into<String>) -> Result<Self, ConfigError> {
        let source = source.into();
        let value: toml::Value =
            toml::from_str(text).map_err(|err| ConfigError::new(format!("invalid TOML: {err}")))?;
        let root = value
            .as_table()
            .ok_or_else(|| ConfigError::new("top level must be a table"))?;

        for key in root.keys() {
            match key.as_str() {
                "version" | "scan_interval_ms" | "profile" => {}
                other => {
                    return Err(ConfigError::new(format!(
                        "unknown root field {other:?} (allowed: version, scan_interval_ms, [[profile]])"
                    )));
                }
            }
        }

        if let Some(version) = root.get("version") {
            let version = version
                .as_integer()
                .ok_or_else(|| ConfigError::new("version must be an integer"))?;
            if version != 1 {
                return Err(ConfigError::new(format!(
                    "unsupported config version {version} (expected 1)"
                )));
            }
        }

        let scan_interval_ms = match root.get("scan_interval_ms") {
            None => DEFAULT_SCAN_INTERVAL_MS,
            Some(value) => {
                let interval = value
                    .as_integer()
                    .ok_or_else(|| ConfigError::new("scan_interval_ms must be an integer"))?;
                if !(MIN_SCAN_INTERVAL_MS as i64..=MAX_SCAN_INTERVAL_MS as i64).contains(&interval)
                {
                    return Err(ConfigError::new(format!(
                        "scan_interval_ms must be between {MIN_SCAN_INTERVAL_MS} and {MAX_SCAN_INTERVAL_MS}, got {interval}"
                    )));
                }
                interval as u64
            }
        };

        let mut profiles = Vec::new();
        if let Some(value) = root.get("profile") {
            let entries = value.as_array().ok_or_else(|| {
                ConfigError::new("profile must be an array of tables; use [[profile]]")
            })?;
            for (index, entry) in entries.iter().enumerate() {
                profiles.push(parse_profile(entry, index)?);
            }
        }
        profiles.extend(builtin_profiles());

        Ok(Self {
            profiles,
            scan_interval_ms,
            source,
        })
    }
}

fn parse_profile(value: &toml::Value, index: usize) -> Result<Profile, ConfigError> {
    let table = value
        .as_table()
        .ok_or_else(|| ConfigError::new(format!("profile[{index}] must be a table")))?;

    for key in table.keys() {
        match key.as_str() {
            "name" | "vid" | "pid" | "select" | "usage_pages" => {}
            other => {
                return Err(ConfigError::new(format!(
                    "profile[{index}]: unknown field {other:?} (allowed: name, vid, pid, select, usage_pages)"
                )));
            }
        }
    }

    let name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ConfigError::new(format!("profile[{index}]: name is required")))?
        .to_string();

    let vid = table
        .get("vid")
        .ok_or_else(|| ConfigError::new(format!("profile[{index}] ({name}): vid is required")))
        .and_then(|value| parse_hex_u16(value, &format!("profile[{index}].vid")))?;
    let pid = table
        .get("pid")
        .ok_or_else(|| ConfigError::new(format!("profile[{index}] ({name}): pid is required")))
        .and_then(|value| parse_hex_u16(value, &format!("profile[{index}].pid")))?;

    let select = table.get("select");
    let usage_pages = table.get("usage_pages");

    let selection = match select {
        Some(value) => {
            let select = value.as_str().ok_or_else(|| {
                ConfigError::new(format!(
                    "profile[{index}] ({name}): select must be a string"
                ))
            })?;
            match select {
                "vendor" => {
                    if usage_pages.is_some() {
                        return Err(ConfigError::new(format!(
                            "profile[{index}] ({name}): usage_pages cannot be combined with select = \"vendor\""
                        )));
                    }
                    Selection::Vendor
                }
                "usage_pages" => {
                    let pages = usage_pages.ok_or_else(|| {
                        ConfigError::new(format!(
                            "profile[{index}] ({name}): usage_pages is required when select = \"usage_pages\""
                        ))
                    })?;
                    Selection::UsagePages(parse_usage_pages(pages, index, &name)?)
                }
                other => {
                    return Err(ConfigError::new(format!(
                        "profile[{index}] ({name}): select must be \"usage_pages\" or \"vendor\", got {other:?}"
                    )));
                }
            }
        }
        None => match usage_pages {
            Some(pages) => Selection::UsagePages(parse_usage_pages(pages, index, &name)?),
            None => {
                return Err(ConfigError::new(format!(
                    "profile[{index}] ({name}): set usage_pages or select = \"vendor\""
                )));
            }
        },
    };

    Ok(Profile {
        name,
        vid,
        pid,
        selection,
    })
}

fn parse_usage_pages(
    value: &toml::Value,
    index: usize,
    name: &str,
) -> Result<Vec<u16>, ConfigError> {
    let values = value.as_array().ok_or_else(|| {
        ConfigError::new(format!(
            "profile[{index}] ({name}): usage_pages must be an array"
        ))
    })?;
    if values.is_empty() {
        return Err(ConfigError::new(format!(
            "profile[{index}] ({name}): usage_pages must not be empty"
        )));
    }
    let mut pages = Vec::new();
    for (page_index, value) in values.iter().enumerate() {
        let page = parse_hex_u16(
            value,
            &format!("profile[{index}].usage_pages[{page_index}]"),
        )?;
        if !pages.contains(&page) {
            pages.push(page);
        }
    }
    Ok(pages)
}

fn parse_hex_u16(value: &toml::Value, field: &str) -> Result<u16, ConfigError> {
    match value {
        toml::Value::Integer(number) if (0..=0xffff).contains(number) => Ok(*number as u16),
        toml::Value::Integer(number) => Err(ConfigError::new(format!(
            "{field}: value must fit in 0..=0xffff, got {number}"
        ))),
        toml::Value::String(text) => {
            let trimmed = text.trim();
            let hex = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if hex.is_empty() {
                return Err(ConfigError::new(format!(
                    "{field}: invalid hex value {text:?}"
                )));
            }
            u16::from_str_radix(hex, 16).map_err(|_| {
                ConfigError::new(format!(
                    "{field}: invalid 16-bit hex value {text:?} (use e.g. \"0x373b\")"
                ))
            })
        }
        _ => Err(ConfigError::new(format!(
            "{field}: expected a hex string or integer"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_has_a87_and_default_interval() {
        let config = Config::builtin();
        assert_eq!(config.scan_interval_ms, 2000);
        assert_eq!(config.profiles.len(), 1);
        assert_eq!(config.profiles[0].name, "atk-a87-pro");
        assert_eq!(config.profiles[0].vid, 0x373b);
        assert_eq!(config.profiles[0].pid, 0x111f);
        assert_eq!(
            config.profiles[0].selection,
            Selection::UsagePages(vec![0xff60, 0xff59])
        );
    }

    #[test]
    fn parses_user_profile_before_builtin() {
        let config = Config::parse(
            r#"
version = 1
scan_interval_ms = 1000

[[profile]]
name = "a87-generic"
vid = "0x373b"
pid = "0x111f"
select = "vendor"

[[profile]]
name = "other"
vid = 0x1234
pid = 0x5678
usage_pages = ["0xff00"]
"#,
            "test",
        )
        .unwrap();

        assert_eq!(config.scan_interval_ms, 1000);
        assert_eq!(config.profiles.len(), 3);
        assert_eq!(config.profiles[0].name, "a87-generic");
        assert_eq!(config.profiles[0].selection, Selection::Vendor);
        assert_eq!(
            config.profiles[1].selection,
            Selection::UsagePages(vec![0xff00])
        );
        assert_eq!(config.profiles[2].name, "atk-a87-pro");
    }

    #[test]
    fn default_interval_when_omitted() {
        let config = Config::parse("version = 1\n", "test").unwrap();
        assert_eq!(config.scan_interval_ms, 2000);
        assert_eq!(config.profiles.len(), 1);
    }

    #[test]
    fn rejects_interval_out_of_range() {
        assert!(Config::parse("scan_interval_ms = 100\n", "test").is_err());
        assert!(Config::parse("scan_interval_ms = 60001\n", "test").is_err());
        assert!(Config::parse("scan_interval_ms = 250\n", "test").is_ok());
        assert!(Config::parse("scan_interval_ms = 60000\n", "test").is_ok());
    }

    #[test]
    fn rejects_invalid_fields() {
        assert!(Config::parse("unknown = 1\n", "test").is_err());
        assert!(Config::parse("version = 2\n", "test").is_err());
        assert!(Config::parse("[[profile]]\nname = \"x\"\nvid = \"0x373b\"\n", "test").is_err());
        assert!(
            Config::parse(
                "[[profile]]\nname = \"x\"\nvid = \"zz\"\npid = \"0x1\"\nselect = \"vendor\"\n",
                "test"
            )
            .is_err()
        );
        assert!(Config::parse(
            "[[profile]]\nname = \"x\"\nvid = \"0x1\"\npid = \"0x2\"\nselect = \"vendor\"\nusage_pages = [\"0xff00\"]\n",
            "test"
        )
        .is_err());
        assert!(
            Config::parse(
                "[[profile]]\nname = \"x\"\nvid = \"0x1\"\npid = \"0x2\"\nusage_pages = []\n",
                "test"
            )
            .is_err()
        );
    }
}

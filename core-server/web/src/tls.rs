use serde::Deserialize;
use std::path::PathBuf;
use unvs_commons::config::ConfigError;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TlsSettings {
    pub enabled: bool,
    pub ca_file: Option<PathBuf>,
    pub cert_file: Option<PathBuf>,
    pub key_file: Option<PathBuf>,
    pub server_name: Option<String>,
    pub insecure_skip_verify: bool,
}

impl TlsSettings {
    pub fn validate(&self, path: &str) -> Result<(), ConfigError> {
        if !self.enabled {
            return Ok(());
        }
        if self.cert_file.is_some() != self.key_file.is_some() {
            return Err(ConfigError::Invalid {
                path: path.to_owned(),
                message: "`cert_file` and `key_file` must be set together".to_owned(),
            });
        }
        for (name, file) in [
            ("ca_file", &self.ca_file),
            ("cert_file", &self.cert_file),
            ("key_file", &self.key_file),
        ] {
            if let Some(file) = file
                && !file.is_file()
            {
                return Err(ConfigError::Invalid {
                    path: format!("{path}.{name}"),
                    message: format!("file `{}` does not exist", file.display()),
                });
            }
        }
        if self.insecure_skip_verify {
            tracing::warn!(setting = path, "TLS certificate verification is disabled");
        }
        Ok(())
    }
}

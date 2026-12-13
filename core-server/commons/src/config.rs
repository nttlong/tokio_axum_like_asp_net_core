use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_yaml_ng::{Mapping, Value};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::any::TypeId;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub const REDACTED: &str = "***";
pub const DEFAULT_ENV_PREFIX: &str = "APP";

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Secret)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Io {
        path: String,
        message: String,
    },
    Parse {
        source: String,
        message: String,
    },
    MissingEnv {
        variable: String,
        path: String,
    },
    MissingSecret {
        store: String,
        key: String,
        path: String,
    },
    UnknownSecretStore {
        store: String,
        path: String,
    },
    SecretCycle {
        chain: Vec<String>,
    },
    MissingSetting {
        path: String,
    },
    Invalid {
        path: String,
        message: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(f, "cannot read configuration file `{path}`: {message}")
            }
            Self::Parse { source, message } => write!(f, "invalid YAML in {source}: {message}"),
            Self::MissingEnv { variable, path } => write!(
                f,
                "`{path}` references environment variable `{variable}`, which is not set (use `${{{variable}:-default}}` for a default)"
            ),
            Self::MissingSecret { store, key, path } => write!(
                f,
                "`{path}` references secret `{key}` in store `{store}`, which does not exist"
            ),
            Self::UnknownSecretStore { store, path } => write!(
                f,
                "`{path}` references unknown secret store `{store}`; built-in stores are `env` and `file`, others are declared under `secrets.stores`"
            ),
            Self::SecretCycle { chain } => {
                write!(
                    f,
                    "secret stores reference each other in a cycle: {}",
                    chain.join(" -> ")
                )
            }
            Self::MissingSetting { path } => write!(f, "required setting `{path}` is missing"),
            Self::Invalid { path, message } => write!(f, "invalid setting `{path}`: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone)]
enum EnvSource {
    Process,
    Map(HashMap<String, String>),
}

impl EnvSource {
    fn get(&self, name: &str) -> Option<String> {
        match self {
            Self::Process => std::env::var(name).ok(),
            Self::Map(map) => map.get(name).cloned(),
        }
    }

    fn vars(&self) -> Vec<(String, String)> {
        match self {
            Self::Process => std::env::vars().collect(),
            Self::Map(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }
}

#[derive(Debug, Clone)]
enum Layer {
    File { path: PathBuf, required: bool },
    Yaml { name: String, text: String },
}

#[derive(Debug, Clone)]
pub struct ConfigLoader {
    layers: Vec<Layer>,
    env: EnvSource,
    env_prefix: Option<String>,
    overrides: Vec<(String, String)>,
}

impl Default for ConfigLoader {
    fn default() -> Self {
        Self {
            layers: Vec::new(),
            env: EnvSource::Process,
            env_prefix: Some(DEFAULT_ENV_PREFIX.to_owned()),
            overrides: Vec::new(),
        }
    }
}

impl ConfigLoader {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.layers.push(Layer::File {
            path: path.into(),
            required: true,
        });
        self
    }

    #[must_use]
    pub fn optional_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.layers.push(Layer::File {
            path: path.into(),
            required: false,
        });
        self
    }

    #[must_use]
    pub fn yaml(mut self, name: impl Into<String>, text: impl Into<String>) -> Self {
        self.layers.push(Layer::Yaml {
            name: name.into(),
            text: text.into(),
        });
        self
    }

    #[must_use]
    pub fn env_vars<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.env = EnvSource::Map(
            vars.into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        );
        self
    }

    #[must_use]
    pub fn env_prefix(mut self, prefix: Option<&str>) -> Self {
        self.env_prefix = prefix.map(str::to_owned);
        self
    }

    #[must_use]
    pub fn set(mut self, path: impl Into<String>, yaml_value: impl Into<String>) -> Self {
        self.overrides.push((path.into(), yaml_value.into()));
        self
    }

    pub fn load(self) -> Result<Config, ConfigError> {
        let mut root = Value::Mapping(Mapping::new());
        let mut sources = Vec::new();
        for layer in &self.layers {
            let (name, text) = match layer {
                Layer::File { path, required } => match std::fs::read_to_string(path) {
                    Ok(text) => (path.display().to_string(), text),
                    Err(error) if !required && error.kind() == std::io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(error) => {
                        return Err(ConfigError::Io {
                            path: path.display().to_string(),
                            message: error.kind().to_string(),
                        });
                    }
                },
                Layer::Yaml { name, text } => (name.clone(), text.clone()),
            };
            let value: Value = if text.trim().is_empty() {
                Value::Mapping(Mapping::new())
            } else {
                serde_yaml_ng::from_str(&text).map_err(|e| ConfigError::Parse {
                    source: name.clone(),
                    message: parse_message(&e),
                })?
            };
            if !matches!(value, Value::Mapping(_) | Value::Null) {
                return Err(ConfigError::Parse {
                    source: name,
                    message: "the top level must be a mapping".to_owned(),
                });
            }
            merge(&mut root, value);
            sources.push(name);
        }
        if let Some(prefix) = &self.env_prefix {
            let marker = format!("{prefix}__");
            let mut vars: Vec<(String, String)> = self
                .env
                .vars()
                .into_iter()
                .filter(|(k, _)| k.starts_with(&marker))
                .collect();
            vars.sort();
            for (key, value) in vars {
                let path = key[marker.len()..]
                    .split("__")
                    .map(str::to_lowercase)
                    .collect::<Vec<_>>()
                    .join(".");
                set_path(&mut root, &path, scalar(&value));
                sources.push(format!("environment {key}"));
            }
        }
        for (path, value) in &self.overrides {
            set_path(&mut root, path, scalar(value));
            sources.push(format!("override {path}"));
        }

        let mut resolver = Resolver {
            env: &self.env,
            raw: root.clone(),
            secret_paths: BTreeSet::new(),
            secret_values: Vec::new(),
            stores: HashMap::new(),
            visiting: Vec::new(),
        };
        let mut resolved = root;
        resolver.walk(&mut resolved, String::new())?;
        let mut secret_values = resolver.secret_values;
        secret_values.retain(|v| !v.is_empty());
        secret_values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        secret_values.dedup();
        Ok(Config {
            root: resolved,
            secret_paths: resolver.secret_paths,
            secret_values,
            sources,
            reads: AtomicU64::new(0),
            value: Arc::new(()),
        })
    }
}

fn parse_message(error: &serde_yaml_ng::Error) -> String {
    match error.location() {
        Some(location) => format!(
            "syntax error at line {}, column {}",
            location.line(),
            location.column()
        ),
        None => "syntax error".to_owned(),
    }
}

fn scalar(text: &str) -> Value {
    match serde_yaml_ng::from_str::<Value>(text) {
        Ok(value @ (Value::Bool(_) | Value::Number(_) | Value::Null)) => value,
        _ => Value::String(text.to_owned()),
    }
}

fn merge(target: &mut Value, overlay: Value) {
    match (target, overlay) {
        (Value::Mapping(base), Value::Mapping(top)) => {
            for (key, value) in top {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (_, Value::Null) => {}
        (target, overlay) => *target = overlay,
    }
}

fn set_path(root: &mut Value, path: &str, value: Value) {
    let mut current = root;
    let parts: Vec<&str> = path.split('.').filter(|p| !p.is_empty()).collect();
    for (i, part) in parts.iter().enumerate() {
        if !matches!(current, Value::Mapping(_)) {
            *current = Value::Mapping(Mapping::new());
        }
        let Value::Mapping(map) = current else {
            return;
        };
        let key = Value::String((*part).to_owned());
        if i + 1 == parts.len() {
            map.insert(key, value);
            return;
        }
        current = map.entry(key).or_insert(Value::Mapping(Mapping::new()));
    }
}

fn get_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        current = current.as_mapping()?.get(part)?;
    }
    Some(current)
}

#[derive(Debug, Clone)]
enum StoreDef {
    Env { prefix: String },
    File { dir: Option<PathBuf> },
}

struct Resolver<'a> {
    env: &'a EnvSource,
    raw: Value,
    secret_paths: BTreeSet<String>,
    secret_values: Vec<String>,
    stores: HashMap<String, StoreDef>,
    visiting: Vec<String>,
}

impl Resolver<'_> {
    fn walk(&mut self, value: &mut Value, path: String) -> Result<(), ConfigError> {
        match value {
            Value::Mapping(map) => {
                for (key, child) in map.iter_mut() {
                    let key = match key {
                        Value::String(s) => s.clone(),
                        other => serde_yaml_ng::to_string(other)
                            .unwrap_or_default()
                            .trim()
                            .to_owned(),
                    };
                    let child_path = if path.is_empty() {
                        key
                    } else {
                        format!("{path}.{key}")
                    };
                    self.walk(child, child_path)?;
                }
            }
            Value::Sequence(items) => {
                for (i, item) in items.iter_mut().enumerate() {
                    self.walk(item, format!("{path}[{i}]"))?;
                }
            }
            Value::String(text) if text.contains("${") || text.contains("$${") => {
                let (resolved, secret, whole) = self.substitute(text, &path)?;
                if secret {
                    self.secret_paths.insert(path.clone());
                    *value = Value::String(resolved);
                } else if whole {
                    *value = scalar(&resolved);
                } else {
                    *value = Value::String(resolved);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn substitute(&mut self, text: &str, path: &str) -> Result<(String, bool, bool), ConfigError> {
        let mut out = String::new();
        let mut secret = false;
        let mut rest = text;
        let mut placeholders = 0;
        let mut literal = false;
        while let Some(start) = rest.find('$') {
            out.push_str(&rest[..start]);
            let tail = &rest[start..];
            if let Some(after) = tail.strip_prefix("$${") {
                out.push_str("${");
                rest = after;
                literal = true;
                continue;
            }
            let Some(body_start) = tail.strip_prefix("${") else {
                out.push('$');
                rest = &tail[1..];
                literal = true;
                continue;
            };
            let Some(end) = body_start.find('}') else {
                return Err(ConfigError::Invalid {
                    path: path.to_owned(),
                    message: "unterminated `${` placeholder".to_owned(),
                });
            };
            let expression = &body_start[..end];
            placeholders += 1;
            if let Some(reference) = expression.strip_prefix("secret:") {
                let (store, key) =
                    reference
                        .split_once(':')
                        .ok_or_else(|| ConfigError::Invalid {
                            path: path.to_owned(),
                            message: "secret references look like `${secret:STORE:KEY}`".to_owned(),
                        })?;
                let value = self.secret(store, key, path)?;
                self.secret_values.push(value.clone());
                out.push_str(&value);
                secret = true;
            } else {
                let (name, default) = match expression.split_once(":-") {
                    Some((name, default)) => (name, Some(default)),
                    None => (expression, None),
                };
                match (self.env.get(name), default) {
                    (Some(value), _) => out.push_str(&value),
                    (None, Some(default)) => out.push_str(default),
                    (None, None) => {
                        return Err(ConfigError::MissingEnv {
                            variable: name.to_owned(),
                            path: path.to_owned(),
                        });
                    }
                }
            }
            rest = &body_start[end + 1..];
        }
        out.push_str(rest);
        let whole = placeholders == 1
            && !literal
            && text.trim().starts_with("${")
            && text.trim().ends_with('}')
            && text.trim().matches("${").count() == 1;
        Ok((out, secret, whole))
    }

    fn store(&mut self, name: &str, path: &str) -> Result<StoreDef, ConfigError> {
        if let Some(def) = self.stores.get(name) {
            return Ok(def.clone());
        }
        let def = match name {
            "env" => StoreDef::Env {
                prefix: String::new(),
            },
            "file" => StoreDef::File { dir: None },
            _ => {
                let store_path = format!("secrets.stores.{name}");
                let Some(raw) = get_path(&self.raw, &store_path).cloned() else {
                    return Err(ConfigError::UnknownSecretStore {
                        store: name.to_owned(),
                        path: path.to_owned(),
                    });
                };
                if self.visiting.iter().any(|v| v == name) {
                    let mut chain = self.visiting.clone();
                    chain.push(name.to_owned());
                    return Err(ConfigError::SecretCycle { chain });
                }
                self.visiting.push(name.to_owned());
                let mut settings = raw;
                let outcome = self.walk(&mut settings, store_path.clone());
                self.visiting.pop();
                outcome?;
                let text = |key: &str| {
                    get_path(&settings, key)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                };
                match text("provider").as_deref() {
                    Some("env") => StoreDef::Env {
                        prefix: text("prefix").unwrap_or_default(),
                    },
                    Some("file") => StoreDef::File {
                        dir: text("dir").map(PathBuf::from),
                    },
                    Some(other) => {
                        return Err(ConfigError::Invalid {
                            path: format!("{store_path}.provider"),
                            message: format!(
                                "unknown secret store provider `{other}`; expected `env` or `file`"
                            ),
                        });
                    }
                    None => {
                        return Err(ConfigError::MissingSetting {
                            path: format!("{store_path}.provider"),
                        });
                    }
                }
            }
        };
        self.stores.insert(name.to_owned(), def.clone());
        Ok(def)
    }

    fn secret(&mut self, store: &str, key: &str, path: &str) -> Result<String, ConfigError> {
        let missing = || ConfigError::MissingSecret {
            store: store.to_owned(),
            key: key.to_owned(),
            path: path.to_owned(),
        };
        match self.store(store, path)? {
            StoreDef::Env { prefix } => self.env.get(&format!("{prefix}{key}")).ok_or_else(missing),
            StoreDef::File { dir } => {
                let file = match dir {
                    Some(_) if key.contains("..") || Path::new(key).is_absolute() => {
                        return Err(ConfigError::Invalid {
                            path: path.to_owned(),
                            message: format!(
                                "secret key `{key}` in store `{store}` must be a relative path inside the store directory"
                            ),
                        });
                    }
                    Some(dir) => dir.join(key),
                    None => PathBuf::from(key),
                };
                std::fs::read_to_string(&file)
                    .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
                    .map_err(|_| missing())
            }
        }
    }
}

pub struct Config<T = ()> {
    root: Value,
    secret_paths: BTreeSet<String>,
    secret_values: Vec<String>,
    sources: Vec<String>,
    reads: AtomicU64,
    value: Arc<T>,
}

impl<T> fmt::Debug for Config<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("type", &std::any::type_name::<T>())
            .field("sources", &self.sources)
            .field("secret_settings", &self.secret_paths.len())
            .finish_non_exhaustive()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::empty()
    }
}

impl Config {
    pub fn empty() -> Self {
        Self {
            root: Value::Mapping(Mapping::new()),
            secret_paths: BTreeSet::new(),
            secret_values: Vec::new(),
            sources: Vec::new(),
            reads: AtomicU64::new(0),
            value: Arc::new(()),
        }
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        ConfigLoader::new().file(path.as_ref()).load()
    }

    pub fn locate(name: &str) -> Result<Self, ConfigError> {
        let beside_exe = exe_dir_file(name)?;
        if beside_exe.is_file() {
            return Self::load(beside_exe);
        }
        let in_current_dir = Path::new(name);
        if in_current_dir.is_file() {
            return Self::load(in_current_dir);
        }
        Ok(Self::empty())
    }

    pub fn from_yaml(text: &str) -> Result<Self, ConfigError> {
        ConfigLoader::new()
            .env_prefix(None)
            .yaml("inline", text)
            .load()
    }

    pub fn typed<T: DeserializeOwned>(self, path: &str) -> Result<Config<T>, ConfigError> {
        let value = self.get::<T>(path)?;
        Ok(Config {
            root: self.root,
            secret_paths: self.secret_paths,
            secret_values: self.secret_values,
            sources: self.sources,
            reads: self.reads,
            value: Arc::new(value),
        })
    }

    pub fn section_of<T: DeserializeOwned>(&self, path: &str) -> Result<Config<T>, ConfigError> {
        let value = self.get::<T>(path)?;
        Ok(Config {
            root: self.root.clone(),
            secret_paths: self.secret_paths.clone(),
            secret_values: self.secret_values.clone(),
            sources: self.sources.clone(),
            reads: AtomicU64::new(0),
            value: Arc::new(value),
        })
    }
}

impl<T: DeserializeOwned> Config<T> {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        Config::load(path)?.typed("")
    }

    pub fn section(path: impl AsRef<Path>, section: &str) -> Result<Self, ConfigError> {
        Config::load(path)?.typed(section)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        Config::from_yaml(text)?.typed("")
    }

    pub fn from_exe_dir() -> Result<Self, ConfigError> {
        Self::new(exe_dir_file("config.yaml")?)
    }
}

pub fn exe_dir_file(name: &str) -> Result<PathBuf, ConfigError> {
    let exe = std::env::current_exe().map_err(|error| ConfigError::Io {
        path: "<current exe>".to_string(),
        message: error.to_string(),
    })?;
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(dir.join(name))
}

impl<T> Deref for Config<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<C> Config<C> {
    pub fn value(&self) -> &Arc<C> {
        &self.value
    }

    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    pub fn reads(&self) -> u64 {
        self.reads.load(Ordering::Relaxed)
    }

    pub fn contains(&self, path: &str) -> bool {
        get_path(&self.root, path).is_some_and(|v| !v.is_null())
    }

    pub fn is_secret(&self, path: &str) -> bool {
        self.secret_paths
            .iter()
            .any(|p| p == path || p.starts_with(&format!("{path}.")))
    }

    pub fn keys(&self, path: &str) -> Vec<String> {
        get_path(&self.root, path)
            .and_then(Value::as_mapping)
            .map(|m| {
                m.keys()
                    .filter_map(|k| k.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ConfigError> {
        self.get_opt(path)?
            .ok_or_else(|| ConfigError::MissingSetting {
                path: path.to_owned(),
            })
    }

    pub fn get_opt<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, ConfigError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let Some(value) = get_path(&self.root, path).filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        serde_yaml_ng::from_value(value.clone())
            .map(Some)
            .map_err(|e| ConfigError::Invalid {
                path: path.to_owned(),
                message: self.redact(&e.to_string()),
            })
    }

    pub fn get_or<T: DeserializeOwned>(&self, path: &str, default: T) -> Result<T, ConfigError> {
        Ok(self.get_opt(path)?.unwrap_or(default))
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for secret in &self.secret_values {
            out = out.replace(secret.as_str(), REDACTED);
        }
        out
    }

    pub fn redacted_yaml(&self) -> String {
        let mut copy = self.root.clone();
        for path in &self.secret_paths {
            set_path(&mut copy, path, Value::String(REDACTED.to_owned()));
        }
        self.redact(&serde_yaml_ng::to_string(&copy).unwrap_or_default())
    }
}

impl crate::di::GraphBuilder {
    pub fn use_config<T: Send + Sync + 'static>(&mut self, config: Config<T>) -> &mut Self {
        if TypeId::of::<T>() != TypeId::of::<()>() {
            self.instance(Arc::clone(&config.value));
        }
        self.instance(Arc::new(config))
    }

    pub fn config_section<T>(&mut self, path: &str) -> &mut Self
    where
        T: DeserializeOwned + Send + Sync + 'static,
    {
        let path = path.to_string();
        self.factory::<T, (Arc<Config>,), ConfigError>(move |(config,)| config.get::<T>(&path))
    }

    pub fn auto_config<T>(&mut self, path: &str) -> &mut Self
    where
        T: DeserializeOwned + Send + Sync + 'static,
    {
        self.auto_with::<T>(|b| {
            b.config_section::<T>(path);
        })
    }

    pub fn auto_config_root<T>(&mut self) -> &mut Self
    where
        T: DeserializeOwned + Send + Sync + 'static,
    {
        self.auto_with::<Config<T>>(|b| {
            b.factory::<Config<T>, (Arc<Config>,), ConfigError>(|(config,)| config.section_of::<T>(""));
        })
    }
}

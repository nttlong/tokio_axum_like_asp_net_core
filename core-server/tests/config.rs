use std::path::PathBuf;
use unvs::web::config::TlsSettings;
use unvs::web::{Config, ConfigError, ConfigLoader, Secret};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "framework-config-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn precedence_is_layers_then_env_then_explicit_overrides() {
    let config = ConfigLoader::new()
        .yaml(
            "base",
            "a: 1\nnested:\n  x: base\n  y: base\nlist: [1, 2]\n",
        )
        .yaml("overlay", "nested:\n  y: overlay\nlist: [3]\n")
        .env_vars([("APP__NESTED__X", "env"), ("APP__A", "2"), ("OTHER", "x")])
        .set("a", "3")
        .load()
        .unwrap();
    assert_eq!(config.get::<i64>("a").unwrap(), 3);
    assert_eq!(config.get::<String>("nested.x").unwrap(), "env");
    assert_eq!(config.get::<String>("nested.y").unwrap(), "overlay");
    assert_eq!(config.get::<Vec<i64>>("list").unwrap(), vec![3]);
    assert_eq!(
        config.sources(),
        [
            "base",
            "overlay",
            "environment APP__A",
            "environment APP__NESTED__X",
            "override a"
        ]
    );
}

#[test]
fn env_prefix_can_be_changed_or_disabled() {
    let custom = ConfigLoader::new()
        .yaml("base", "a: 1\n")
        .env_vars([("SVC__A", "5"), ("APP__A", "9")])
        .env_prefix(Some("SVC"))
        .load()
        .unwrap();
    assert_eq!(custom.get::<i64>("a").unwrap(), 5);
    let none = ConfigLoader::new()
        .yaml("base", "a: 1\n")
        .env_vars([("APP__A", "9")])
        .env_prefix(None)
        .load()
        .unwrap();
    assert_eq!(none.get::<i64>("a").unwrap(), 1);
}

#[test]
fn environment_substitution_with_defaults_and_escape() {
    let config = ConfigLoader::new()
        .yaml(
            "base",
            "host: \"${HOST}\"\nport: \"${PORT:-8080}\"\nurl: \"http://${HOST}:${PORT:-80}/x\"\nliteral: \"$${HOST}\"\nflag: \"${FLAG}\"\n",
        )
        .env_vars([("HOST", "db.internal"), ("FLAG", "true")])
        .load()
        .unwrap();
    assert_eq!(config.get::<String>("host").unwrap(), "db.internal");
    assert_eq!(config.get::<u16>("port").unwrap(), 8080);
    assert_eq!(
        config.get::<String>("url").unwrap(),
        "http://db.internal:80/x"
    );
    assert_eq!(config.get::<String>("literal").unwrap(), "${HOST}");
    assert!(config.get::<bool>("flag").unwrap());
}

#[test]
fn missing_environment_variable_names_variable_and_setting() {
    let error = ConfigLoader::new()
        .yaml("base", "db:\n  url: \"${DATABASE_URL}\"\n")
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap_err();
    assert_eq!(
        error,
        ConfigError::MissingEnv {
            variable: "DATABASE_URL".into(),
            path: "db.url".into()
        }
    );
    assert!(error.to_string().contains(":-default"));
}

#[test]
fn secret_references_are_resolved_and_redacted() {
    let dir = scratch("secrets");
    std::fs::write(dir.join("db_password"), "file-pass\n").unwrap();
    let yaml = format!(
        "secrets:\n  stores:\n    vault_files:\n      provider: file\n      dir: '{}'\ndb:\n  password: \"${{secret:env:DB_PASSWORD}}\"\n  file_password: \"${{secret:vault_files:db_password}}\"\n  url: \"postgres://app:${{secret:env:DB_PASSWORD}}@db/app\"\n",
        dir.display()
    );
    let config = ConfigLoader::new()
        .yaml("base", yaml)
        .env_vars([("DB_PASSWORD", "env-pass-123")])
        .load()
        .unwrap();
    assert_eq!(
        config.get::<Secret>("db.password").unwrap().expose(),
        "env-pass-123"
    );
    assert_eq!(
        config.get::<Secret>("db.file_password").unwrap().expose(),
        "file-pass"
    );
    assert!(config.is_secret("db.password"));
    assert!(config.is_secret("db.url"));
    assert!(!config.is_secret("secrets"));
    let secret = config.get::<Secret>("db.password").unwrap();
    assert_eq!(format!("{secret} {secret:?}"), "*** ***");

    let dump = config.redacted_yaml();
    assert!(!dump.contains("env-pass-123"), "{dump}");
    assert!(!dump.contains("file-pass"), "{dump}");
    assert!(dump.contains("***"));

    let error = config.get::<u32>("db.password").unwrap_err();
    assert!(!error.to_string().contains("env-pass-123"), "{error}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn missing_secret_and_unknown_store_are_errors_without_values() {
    let missing = ConfigLoader::new()
        .yaml("base", "a: \"${secret:env:NOPE}\"\n")
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap_err();
    assert!(matches!(missing, ConfigError::MissingSecret { ref key, .. } if key == "NOPE"));

    let unknown = ConfigLoader::new()
        .yaml("base", "a: \"${secret:vault:x}\"\n")
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap_err();
    assert!(
        matches!(unknown, ConfigError::UnknownSecretStore { ref store, .. } if store == "vault")
    );
}

#[test]
fn secret_store_bootstrap_cycles_are_detected() {
    let error = ConfigLoader::new()
        .yaml(
            "base",
            "secrets:\n  stores:\n    a:\n      provider: file\n      dir: \"${secret:b:dir}\"\n    b:\n      provider: file\n      dir: \"${secret:a:dir}\"\n",
        )
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap_err();
    assert!(matches!(error, ConfigError::SecretCycle { .. }), "{error}");
}

#[test]
fn file_secret_keys_cannot_escape_their_directory() {
    let dir = scratch("escape");
    let yaml = format!(
        "secrets:\n  stores:\n    files:\n      provider: file\n      dir: '{}'\nx: \"${{secret:files:../etc/passwd}}\"\n",
        dir.display()
    );
    let error = ConfigLoader::new()
        .yaml("base", yaml)
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap_err();
    assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn invalid_yaml_reports_location() {
    let error = Config::from_yaml("a: [1, 2\n").unwrap_err();
    assert!(matches!(error, ConfigError::Parse { .. }));
    assert!(error.to_string().contains("line"), "{error}");
    let scalar = Config::from_yaml("just a string").unwrap_err();
    assert!(scalar.to_string().contains("mapping"));
}

#[test]
fn missing_files_are_io_errors_unless_optional() {
    let missing = ConfigLoader::new()
        .file("does/not/exist.yaml")
        .load()
        .unwrap_err();
    assert!(matches!(missing, ConfigError::Io { .. }));
    let optional = ConfigLoader::new()
        .optional_file("does/not/exist.yaml")
        .env_vars(Vec::<(String, String)>::new())
        .load()
        .unwrap();
    assert!(optional.sources().is_empty());
}

#[test]
fn typed_access_and_missing_settings() {
    let config = Config::from_yaml("server:\n  port: 8080\n  name: api\n").unwrap();
    assert_eq!(config.get::<u16>("server.port").unwrap(), 8080);
    assert_eq!(config.get_or::<u32>("server.workers", 4).unwrap(), 4);
    assert_eq!(config.get_opt::<String>("server.none").unwrap(), None);
    assert_eq!(
        config.get::<String>("server.missing").unwrap_err(),
        ConfigError::MissingSetting {
            path: "server.missing".into()
        }
    );
    assert!(matches!(
        config.get::<u8>("server.name").unwrap_err(),
        ConfigError::Invalid { .. }
    ));
    assert_eq!(config.keys("server"), ["port", "name"]);
    let reads = config.reads();
    let _ = config.get::<u16>("server.port");
    assert_eq!(config.reads(), reads + 1);
}

#[test]
fn tls_settings_validate_files_and_pairs() {
    let dir = scratch("tls");
    let ca = dir.join("ca.pem");
    std::fs::write(&ca, "x").unwrap();
    let config = Config::from_yaml(&format!(
        "tls:\n  enabled: true\n  ca_file: '{}'\n  server_name: db.internal\n",
        ca.display()
    ))
    .unwrap();
    let tls: TlsSettings = config.get("tls").unwrap();
    tls.validate("tls").unwrap();
    assert_eq!(tls.server_name.as_deref(), Some("db.internal"));

    let half = TlsSettings {
        enabled: true,
        cert_file: Some(ca.clone()),
        ..TlsSettings::default()
    };
    assert!(half.validate("tls").is_err());

    let missing = TlsSettings {
        enabled: true,
        ca_file: Some(dir.join("nope.pem")),
        ..TlsSettings::default()
    };
    let error = missing.validate("tls").unwrap_err();
    assert!(error.to_string().contains("tls.ca_file"), "{error}");

    assert!(TlsSettings::default().validate("tls").is_ok());
    let unknown = Config::from_yaml("tls:\n  enabeld: true\n").unwrap();
    assert!(unknown.get::<TlsSettings>("tls").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

use super::{IngestPilotConfig, TlsBridge};
use std::{os::unix::fs::PermissionsExt, path::Path};

pub fn config(
    dir: &Path,
    name: &str,
    tls: &TlsBridge,
    graph: &str,
    policy: &str,
) -> IngestPilotConfig {
    // Startup compares the configured root with canonical database paths, and
    // a temporary directory may sit behind a symlink (macOS `/var`).
    let dir = &dir.canonicalize().unwrap();
    let credentials = dir.join(format!("{name}.credentials"));
    let ca = dir.join(format!("{name}.der"));
    std::fs::write(&credentials,br#"{"access_key_id":"AKIAIOSFODNN7EXAMPLE","secret_access_key":"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"}"#).unwrap();
    std::fs::write(&ca, &tls.der).unwrap();
    for p in [&credentials, &ca] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let text = format!(
        r#"
enabled = true
graph = "{graph}"
root = "{}"
inventory = "{}"
profile = "test-witness"
endpoint = "{}"
bucket = "witness"
region = "us-east-1"
prefix = "lineage/test"
timeout_secs = 1
installed_policy = "{policy}"
credentials_file = "{}"
witness_ca_file = "{}"
catalog_file = "{}"
memory_mib = 64
"#,
        dir.display(),
        dir.join(format!("{name}.inventory")).display(),
        tls.endpoint,
        credentials.display(),
        ca.display(),
        dir.join("published.json").display()
    );
    let path = dir.join(format!("{name}.toml"));
    std::fs::write(&path, &text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    toml::from_str(&text).unwrap()
}

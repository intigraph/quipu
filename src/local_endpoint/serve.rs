//! Start the local listener from a configuration file, failing closed.
//!
//! `quipu-server --local-endpoint <path>` reads one TOML file:
//!
//! ```toml
//! manifest = "/srv/quipu/local/manifest.json"     # LocalManifest JSON
//! socket = "/run/quipu/local.sock"                # created 0600, never replaced
//! credentials = "/srv/quipu/local/tokens.json"    # LocalCredential list (digests)
//! loopback = "127.0.0.1:3031"                     # optional, loopback only
//! ```
//!
//! Nothing is served unless every check passes: the configuration parses with
//! no unknown field, the manifest and credential files are regular files that
//! only their owner can read or write, the credential list is non-empty and
//! valid, the manifest generation activates, the loopback address (if any) is
//! loopback and the socket path does not already exist.
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use tokio::net::{TcpListener, UnixListener};

use super::LocalEndpoint;
use super::listen::{LocalAuth, LocalCredential, bind_unix, check_loopback};
use super::manifest::LocalManifest;
use crate::{Error, Result};

/// The listener's configuration file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenConfig {
    /// The manifest generation to activate.
    pub manifest: PathBuf,
    /// The Unix socket to create.
    pub socket: PathBuf,
    /// The owner-only credential file: a JSON list of [`LocalCredential`].
    pub credentials: PathBuf,
    /// An optional loopback TCP address for URL-only clients.
    #[serde(default)]
    pub loopback: Option<SocketAddr>,
}

fn refused(message: &str) -> Error {
    Error::PolicyDenied(format!("local listener config: {message}"))
}

impl ListenConfig {
    /// Read and parse the configuration file.
    ///
    /// # Errors
    /// An unreadable or malformed file, or an unknown field.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| refused(&format!("cannot read {}: {e}", path.display())))?;
        toml::from_str(&text).map_err(|e| refused(&format!("malformed: {e}")))
    }
}

/// Read a private file: a regular file (not a symlink) with no group or
/// other permission bits.
fn read_private(path: &Path, what: &str) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = path
        .symlink_metadata()
        .map_err(|e| refused(&format!("cannot read the {what} file: {e}")))?;
    if !meta.is_file() {
        return Err(refused(&format!("the {what} file is not a regular file")));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(refused(&format!(
            "the {what} file must be readable by its owner only"
        )));
    }
    std::fs::read_to_string(path).map_err(|e| refused(&format!("cannot read the {what} file: {e}")))
}

/// A validated, bound listener that is not serving yet.
pub struct Listening {
    endpoint: Arc<LocalEndpoint>,
    auth: Arc<LocalAuth>,
    unix: UnixListener,
    tcp: Option<TcpListener>,
    socket: PathBuf,
}

/// Validate `config`, activate its manifest and bind its listeners.
///
/// # Errors
/// Any failed check named in the module documentation. Nothing is bound
/// before every file has been validated.
pub async fn start(config: &ListenConfig) -> Result<Listening> {
    let credentials: Vec<LocalCredential> =
        serde_json::from_str(&read_private(&config.credentials, "credentials")?)
            .map_err(|_| refused("the credentials file is not a credential list"))?;
    if credentials.is_empty() {
        return Err(refused("the credentials file names no credential"));
    }
    let auth = LocalAuth::new(credentials)?;
    let (manifest, _) = LocalManifest::from_json(&read_private(&config.manifest, "manifest")?)?;
    if let Some(addr) = config.loopback {
        check_loopback(addr).map_err(|e| refused(&e.to_string()))?;
    }
    let endpoint = LocalEndpoint::open(manifest)?;
    let unix = bind_unix(&config.socket)
        .map_err(|e| refused(&format!("cannot bind {}: {e}", config.socket.display())))?;
    let tcp = match config.loopback {
        Some(addr) => match TcpListener::bind(addr).await {
            Ok(tcp) => Some(tcp),
            Err(e) => {
                let _ = std::fs::remove_file(&config.socket);
                return Err(refused(&format!("cannot bind {addr}: {e}")));
            }
        },
        None => None,
    };
    Ok(Listening {
        endpoint: Arc::new(endpoint),
        auth: Arc::new(auth),
        unix,
        tcp,
        socket: config.socket.clone(),
    })
}

impl Listening {
    /// The socket this listener created.
    #[must_use]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The bound loopback address, if one was configured.
    #[must_use]
    pub fn loopback(&self) -> Option<SocketAddr> {
        self.tcp.as_ref().and_then(|t| t.local_addr().ok())
    }

    /// Serve until either listener fails, then remove the socket.
    ///
    /// # Errors
    /// An I/O failure of either listener.
    pub async fn serve(self) -> std::io::Result<()> {
        let unix = super::listen::serve_unix(self.unix, self.endpoint.clone(), self.auth.clone());
        let result = match self.tcp {
            Some(tcp) => {
                let tcp = super::listen::serve_loopback(tcp, self.endpoint, self.auth);
                tokio::select! {
                    r = unix => r,
                    r = tcp => r,
                }
            }
            None => unix.await,
        };
        let _ = std::fs::remove_file(&self.socket);
        result
    }
}

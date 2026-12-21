//! The local listener: HTTP over an owner-only Unix socket, or an
//! authenticated loopback TCP listener for URL-only clients.
//!
//! Every request authenticates before routing, and fails closed. A request
//! carries exactly one `Authorization: Bearer <token>` header. On the socket
//! the kernel-reported peer UID must also match the credential's UID, so a
//! shared UID still needs distinct tokens. On loopback only credentials
//! marked `loopback` are accepted. Credentials are held as SHA-256 digests,
//! never logged, and never echoed in a response body.
use std::fmt;
use std::net::SocketAddr;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::serve::IncomingStream;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::{TcpListener, UnixListener};

use super::{LocalEndpoint, LocalResponse};
use crate::{Error, Result};

/// The operations this listener serves. Everything else is refused.
pub const OPERATIONS: &[&str] = &[
    "GET /version",
    "GET /metrics",
    "POST /query",
    "POST /search",
    "POST /shapes",
    "POST /knot",
    "POST /episode",
];

/// One local credential: a principal, its token digest and where it applies.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCredential {
    /// The local principal this credential authenticates.
    pub principal: String,
    /// Lowercase hex SHA-256 of the bearer token. The token itself is never held.
    pub token_sha256: String,
    /// The Unix peer UID that may present it on the socket.
    #[serde(default)]
    pub uid: Option<u32>,
    /// Whether the loopback TCP listener accepts it.
    #[serde(default)]
    pub loopback: bool,
}

impl fmt::Debug for LocalCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalCredential")
            .field("principal", &self.principal)
            .field("token_sha256", &"<redacted>")
            .field("uid", &self.uid)
            .field("loopback", &self.loopback)
            .finish()
    }
}

/// The validated local principal map.
#[derive(Debug, Clone)]
pub struct LocalAuth {
    credentials: Vec<LocalCredential>,
}

/// How a connection reached the listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    /// The Unix socket, with the kernel-reported peer UID when available.
    Unix(Option<u32>),
    /// The loopback TCP listener, from a loopback address.
    Loopback,
    /// Anything else. Always refused.
    Refused,
}

impl Connected<IncomingStream<'_, UnixListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, UnixListener>) -> Self {
        Self::Unix(stream.io().peer_cred().ok().map(|c| c.uid()))
    }
}

impl Connected<IncomingStream<'_, TcpListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        if stream.remote_addr().ip().is_loopback() {
            Self::Loopback
        } else {
            Self::Refused
        }
    }
}

fn refused(message: &str) -> Error {
    Error::PolicyDenied(format!("local listener: {message}"))
}

/// The lowercase hex SHA-256 of a token, as `token_sha256` expects it.
#[must_use]
pub fn token_digest(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl LocalAuth {
    /// Validate a principal map. Every credential names a principal, a
    /// well-formed digest and at least one transport; no two share a token.
    ///
    /// # Errors
    /// [`Error::PolicyDenied`] naming the first violated invariant.
    pub fn new(credentials: Vec<LocalCredential>) -> Result<Self> {
        let mut digests = std::collections::BTreeSet::new();
        for c in &credentials {
            if c.principal.is_empty() {
                return Err(refused("a credential principal is empty"));
            }
            let d = &c.token_sha256;
            if d.len() != 64 || !d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(refused("token_sha256 must be 64 lowercase hex digits"));
            }
            if c.uid.is_none() && !c.loopback {
                return Err(refused("a credential needs a uid or loopback"));
            }
            if !digests.insert(d.as_str()) {
                return Err(refused("two credentials share one token"));
            }
        }
        Ok(Self { credentials })
    }

    /// The principal this request authenticates as, or `None`. Missing,
    /// repeated or malformed credentials, an unknown token and a token
    /// presented over the wrong transport or by the wrong UID all fail.
    #[must_use]
    pub fn authenticate(&self, peer: Peer, headers: &HeaderMap) -> Option<&str> {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let (Some(value), None) = (values.next(), values.next()) else {
            return None;
        };
        let token = value.to_str().ok()?.strip_prefix("Bearer ")?;
        if token.is_empty() {
            return None;
        }
        let presented = Sha256::digest(token.as_bytes());
        // Compare against every credential without an early exit.
        let mut found = None;
        for c in &self.credentials {
            let Ok(stored) = hex::decode(&c.token_sha256) else {
                continue;
            };
            let diff = stored
                .iter()
                .zip(presented.iter())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b));
            if diff == 0 && stored.len() == presented.len() {
                found = Some(c);
            }
        }
        let c = found?;
        let admitted = match peer {
            Peer::Unix(Some(uid)) => c.uid == Some(uid),
            Peer::Loopback => c.loopback,
            Peer::Unix(None) | Peer::Refused => false,
        };
        admitted.then_some(c.principal.as_str())
    }
}

#[derive(Clone)]
struct Shared {
    endpoint: Arc<LocalEndpoint>,
    auth: Arc<LocalAuth>,
}

/// The local-profile router. Serve it with connect info of type [`Peer`].
pub fn router(endpoint: Arc<LocalEndpoint>, auth: Arc<LocalAuth>) -> Router {
    Router::new()
        .fallback(dispatch)
        .with_state(Shared { endpoint, auth })
}

/// Create an owner-only (0600) Unix socket at `path`. An existing path is
/// refused rather than replaced.
///
/// # Errors
/// An existing path or a bind or permission failure.
pub fn bind_unix(path: &Path) -> std::io::Result<UnixListener> {
    let (listener, mut guard) = bind_guarded(path)?;
    // The low-level API transfers path cleanup to its caller.
    guard.path = None;
    Ok(listener)
}

pub(super) struct SocketGuard {
    path: Option<PathBuf>,
    dev: u64,
    ino: u64,
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if let Some(path) = &self.path
            && let Ok(meta) = path.symlink_metadata()
            && meta.file_type().is_socket()
            && (meta.dev(), meta.ino()) == (self.dev, self.ino)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn bind_guarded(path: &Path) -> std::io::Result<(UnixListener, SocketGuard)> {
    if path.symlink_metadata().is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "the socket path already exists",
        ));
    }
    let listener = UnixListener::bind(path)?;
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_socket() {
        return Err(std::io::Error::other("socket path replaced during bind"));
    }
    let guard = SocketGuard {
        path: Some(path.to_owned()),
        dev: meta.dev(),
        ino: meta.ino(),
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, guard))
}

/// Serve the local profile on a Unix socket until the future is dropped.
///
/// # Errors
/// An I/O failure of the listener.
pub async fn serve_unix(
    listener: UnixListener,
    endpoint: Arc<LocalEndpoint>,
    auth: Arc<LocalAuth>,
) -> std::io::Result<()> {
    let app = router(endpoint, auth).into_make_service_with_connect_info::<Peer>();
    axum::serve(listener, app).await
}

/// Serve the local profile on a loopback TCP listener. A listener bound to
/// any non-loopback address is refused before it accepts a connection.
///
/// # Errors
/// A non-loopback bind or an I/O failure of the listener.
pub async fn serve_loopback(
    listener: TcpListener,
    endpoint: Arc<LocalEndpoint>,
    auth: Arc<LocalAuth>,
) -> std::io::Result<()> {
    check_loopback(listener.local_addr()?)?;
    let app = router(endpoint, auth).into_make_service_with_connect_info::<Peer>();
    axum::serve(listener, app).await
}

/// Refuse any address that is not loopback.
///
/// # Errors
/// [`std::io::ErrorKind::PermissionDenied`] for a non-loopback address.
pub fn check_loopback(addr: SocketAddr) -> std::io::Result<()> {
    if addr.ip().is_loopback() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the local listener never binds a non-loopback interface",
        ))
    }
}

async fn dispatch(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<Peer>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(principal) = shared.auth.authenticate(peer, &headers).map(str::to_owned) else {
        return respond(LocalResponse::refuse(
            401,
            "local_identity_required",
            "missing or invalid local binding",
        ));
    };
    let route = (method.as_str(), uri.path());
    match route {
        ("GET", "/version") => respond(LocalResponse::ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "profile": "local",
            "operations": OPERATIONS,
        }))),
        ("GET", "/metrics") => (
            [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
            shared.endpoint.metrics_text(),
        )
            .into_response(),
        ("POST", "/query" | "/search" | "/shapes" | "/knot" | "/episode") => {
            let Ok(input) = serde_json::from_slice::<Value>(&body) else {
                return respond(LocalResponse::refuse(
                    400,
                    "invalid_request",
                    "the request body must be JSON",
                ));
            };
            let minimums: Vec<String> = headers
                .get_all("x-quipu-min-source-tx")
                .iter()
                .map(|v| v.to_str().unwrap_or_default().to_owned())
                .collect();
            let path = route.1.to_owned();
            let endpoint = shared.endpoint;
            let answer = tokio::task::spawn_blocking(move || {
                let minimums: Vec<&str> = minimums.iter().map(String::as_str).collect();
                let p = Some(principal.as_str());
                match path.as_str() {
                    "/query" => endpoint.query(p, &input, &minimums),
                    "/search" => endpoint.search(p, &input, &minimums),
                    "/shapes" => endpoint.shapes(p, &input),
                    "/knot" => endpoint.knot(p, &input),
                    _ => endpoint.episode(p, &input),
                }
            })
            .await;
            respond(answer.unwrap_or_else(|_| {
                LocalResponse::refuse(503, "owner_unavailable", "the request did not complete")
            }))
        }
        _ => respond(LocalResponse::refuse(
            404,
            "operation_not_local",
            "this operation is not served by the local profile",
        )),
    }
}

fn respond(answer: LocalResponse) -> Response {
    let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (status, axum::Json(answer.body)).into_response();
    for (name, value) in answer.headers {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::try_from(name),
            header::HeaderValue::try_from(value),
        ) {
            response.headers_mut().append(name, value);
        }
    }
    response
}

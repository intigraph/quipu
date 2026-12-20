//! Starting the listener from a configuration file, as `quipu-server
//! --local-endpoint` does: a temp socket, digests from a private file, and
//! every misconfiguration refused before anything is bound.
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::local_endpoint::listen::token_digest;
use crate::local_endpoint::serve::{ListenConfig, start};

const TOKEN: &str = "configured-token-for-lead-a";

fn private(path: &Path, text: &str, mode: u32) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Write the manifest, credentials and TOML config; return the config path.
fn configure(f: &Fixture, extra: &str) -> PathBuf {
    let uid = rustix::process::getuid().as_raw();
    private(
        &f.root.join("manifest.json"),
        &f.manifest.to_string(),
        0o600,
    );
    let credentials = json!([{"principal": "lead-a", "token_sha256": token_digest(TOKEN),
                              "uid": uid, "loopback": true}]);
    private(&f.root.join("tokens.json"), &credentials.to_string(), 0o600);
    let config = f.root.join("local.toml");
    std::fs::write(
        &config,
        format!(
            "manifest = {:?}\nsocket = {:?}\ncredentials = {:?}\n{extra}",
            f.root.join("manifest.json"),
            f.root.join("local.sock"),
            f.root.join("tokens.json"),
        ),
    )
    .unwrap();
    config
}

fn get(socket: &Path, path: &str, token: Option<&str>) -> (u16, String) {
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let request = format!("GET {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\n{auth}\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_owned())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_configured_listener_serves_the_local_profile_on_a_temp_socket() {
    let f = fixture();
    let config = ListenConfig::load(&configure(&f, "loopback = \"127.0.0.1:0\"\n")).unwrap();
    let rt = runtime();
    let listening = rt.block_on(start(&config)).unwrap();
    let socket = listening.socket().to_path_buf();
    assert!(listening.loopback().is_some_and(|a| a.ip().is_loopback()));
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (mut signal, shutdown) = futures::channel::oneshot::channel::<()>();
    let task = rt.spawn(listening.serve_until(async move {
        let _ = shutdown.await;
    }));

    let (status, body) = get(&socket, "/version", Some(TOKEN));
    assert_eq!(status, 200, "{body}");
    let version: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(version["profile"], "local");
    assert!(
        version["operations"]
            .as_array()
            .unwrap()
            .contains(&json!("POST /shapes"))
    );
    // Fails closed: no token, a wrong token.
    assert_eq!(get(&socket, "/version", None).0, 401);
    assert_eq!(get(&socket, "/version", Some("wrong")).0, 401);
    // A second listener on the same socket path is refused, never replaced.
    let again = rt.block_on(start(&config)).err().unwrap().to_string();
    assert!(again.contains("cannot bind"), "{again}");
    task.abort();
    assert!(rt.block_on(task).unwrap_err().is_cancelled());
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), signal.cancellation())
            .await
            .expect("Axum retained the shutdown signal after cancellation");
    });
    assert!(!socket.exists());
    drop(rt.block_on(start(&config)).unwrap());
    assert!(!socket.exists());
}

#[test]
fn misconfiguration_is_refused_before_anything_is_bound() {
    let f = fixture();
    let path = configure(&f, "");
    let rt = runtime();
    let socket = f.root.join("local.sock");
    let refuse = |config: &ListenConfig| rt.block_on(start(config)).err().unwrap().to_string();

    // Unknown fields and missing files.
    std::fs::write(f.root.join("bad.toml"), "socket = \"/tmp/x\"\nport = 1\n").unwrap();
    assert!(ListenConfig::load(&f.root.join("bad.toml")).is_err());
    assert!(ListenConfig::load(&f.root.join("absent.toml")).is_err());

    let good = ListenConfig::load(&path).unwrap();
    // A credential file others can read.
    std::fs::set_permissions(&good.credentials, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(refuse(&good).contains("owner only"));
    std::fs::set_permissions(&good.credentials, std::fs::Permissions::from_mode(0o600)).unwrap();
    // An empty credential list.
    private(&good.credentials, "[]", 0o600);
    assert!(refuse(&good).contains("no credential"));
    private(
        &good.credentials,
        &json!([{"principal": "lead-a", "token_sha256": token_digest(TOKEN), "loopback": true}])
            .to_string(),
        0o600,
    );
    // A manifest others can read.
    std::fs::set_permissions(&good.manifest, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(refuse(&good).contains("owner only"));
    std::fs::set_permissions(&good.manifest, std::fs::Permissions::from_mode(0o600)).unwrap();
    // A public loopback address.
    let mut public = good.clone();
    public.loopback = Some("0.0.0.0:3031".parse().unwrap());
    assert!(refuse(&public).contains("non-loopback"));
    assert!(socket.symlink_metadata().is_err(), "nothing may be bound");
}

#[test]
fn socket_is_reusable_after_drop_shutdown_and_loopback_failure() {
    let f = fixture();
    let mut config = ListenConfig::load(&configure(&f, "")).unwrap();
    let rt = runtime();
    drop(rt.block_on(start(&config)).unwrap());
    assert!(!config.socket.exists());
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    config.loopback = Some(occupied.local_addr().unwrap());
    assert!(
        rt.block_on(start(&config))
            .err()
            .unwrap()
            .to_string()
            .contains("cannot bind")
    );
    assert!(!config.socket.exists());
    config.loopback = Some("127.0.0.1:0".parse().unwrap());
    let listener = rt.block_on(start(&config)).unwrap();
    rt.block_on(listener.serve_until(async {})).unwrap();
    assert!(!config.socket.exists());
    drop(rt.block_on(start(&config)).unwrap());
}

#[test]
fn cleanup_preserves_replacement_sockets_and_regular_files() {
    let f = fixture();
    let config = ListenConfig::load(&configure(&f, "")).unwrap();
    let rt = runtime();
    let listening = rt.block_on(start(&config)).unwrap();
    std::fs::remove_file(&config.socket).unwrap();
    let replacement = std::os::unix::net::UnixListener::bind(&config.socket).unwrap();
    rt.block_on(listening.serve_until(async {})).unwrap();
    std::os::unix::net::UnixStream::connect(&config.socket).unwrap();
    drop(replacement);
    std::fs::remove_file(&config.socket).unwrap();
    let listening = rt.block_on(start(&config)).unwrap();
    std::fs::remove_file(&config.socket).unwrap();
    std::fs::write(&config.socket, "replacement").unwrap();
    drop(listening);
    assert_eq!(
        std::fs::read_to_string(&config.socket).unwrap(),
        "replacement"
    );
}

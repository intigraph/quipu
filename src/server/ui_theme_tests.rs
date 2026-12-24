//! The UI's shared control-page theme is a pinned release, served from this
//! origin. These tests fail on drift between the pin (`ui/theme.pin.json`),
//! the vendored copy (`ui/vendor/theme/<release>/`), the bytes the server
//! serves and the stylesheets `ui/index.html` links.

use std::{fs, path::PathBuf, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use super::{SharedStore, StoreHandle, assets};

fn ui_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("ui")
        .join(rel)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn json(rel: &str) -> Value {
    let bytes = fs::read(ui_path(rel)).unwrap_or_else(|e| panic!("read ui/{rel}: {e}"));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("ui/{rel} is not JSON: {e}"))
}

fn pin() -> Value {
    json("theme.pin.json")
}

fn release_dir() -> String {
    format!("vendor/theme/{}", assets::THEME_RELEASE)
}

fn styles() -> Vec<String> {
    pin()["styles"]
        .as_array()
        .expect("pin styles")
        .iter()
        .map(|s| s.as_str().expect("style name").to_string())
        .collect()
}

/// The release name is `<version>-<first 12 hex of bundle>`; the pin names a
/// reviewed tag and commit, and the folder the server serves is that release.
#[test]
fn theme_pin_names_the_served_release() {
    let pin = pin();
    assert_eq!(pin["schema"], "quipu-theme-pin/1");
    let version = pin["version"].as_str().expect("pin version");
    let commit = pin["commit"].as_str().expect("pin commit");
    assert_eq!(
        pin["tag"].as_str(),
        Some(format!("rikuy-v{version}").as_str())
    );
    assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(pin["release"].as_str(), Some(assets::THEME_RELEASE));
    let (v, short) = assets::THEME_RELEASE.split_once('-').expect("release name");
    assert_eq!(v, version);
    assert!(short.len() == 12 && short.bytes().all(|b| b.is_ascii_hexdigit()));
}

/// The vendored folder still gives the pinned release: the bundle digest is
/// recomputed from the files the way the release tool computes it (each file's
/// size and SHA-256, sorted by path, then the styles, as compact JSON), and its
/// first 12 hex characters must be the ones in the release name. Any edited,
/// added or removed file changes it.
#[test]
fn vendored_theme_files_give_the_pinned_release() {
    let mut names: Vec<String> = fs::read_dir(ui_path(&release_dir()))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let entries: Vec<String> = names
        .iter()
        .map(|path| {
            let bytes = fs::read(ui_path(&format!("{}/{path}", release_dir()))).unwrap();
            format!(
                "{{\"bytes\":{},\"path\":{},\"sha256\":\"{}\"}}",
                bytes.len(),
                serde_json::to_string(path).unwrap(),
                sha256_hex(&bytes)
            )
        })
        .collect();
    let canonical = format!(
        "{{\"files\":[{}],\"styles\":{}}}",
        entries.join(","),
        serde_json::to_string(&styles()).unwrap()
    );
    let bundle = sha256_hex(canonical.as_bytes());
    let short = assets::THEME_RELEASE.split_once('-').unwrap().1;
    assert_eq!(
        &bundle[..12],
        short,
        "the vendored theme files no longer give the pinned release"
    );
    for style in styles() {
        assert!(
            names.contains(&style),
            "pinned style {style} is not vendored"
        );
    }
}

/// The server serves each linked stylesheet at its release address with the
/// exact vendored bytes, as text/css, and with no other host in it.
#[tokio::test]
async fn served_theme_files_equal_the_vendored_release() {
    let store = quipu::Store::open_in_memory().unwrap();
    let shared: SharedStore = Arc::new(StoreHandle::writer_only(store));
    let app = assets::routes().with_state(shared);
    for style in styles() {
        let route = format!("/{}/{style}", release_dir());
        let response = app
            .clone()
            .oneshot(Request::get(&route).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{route}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/css",
            "{route}"
        );
        let served = to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let vendored = fs::read(ui_path(&format!("{}/{style}", release_dir()))).unwrap();
        assert_eq!(
            served.as_ref(),
            vendored.as_slice(),
            "{route} differs from the vendored file"
        );
        let text = String::from_utf8(vendored).unwrap();
        assert!(!text.contains("http:") && !text.contains("https:") && !text.contains("//cdn"));
    }
}

/// The page links exactly the release's styles, in order, from this origin,
/// and its own palette is drawn from the theme tokens instead of copied values.
#[test]
fn ui_links_the_pinned_styles_and_copies_no_palette_values() {
    let html = assets::UI_HTML;
    let linked: Vec<&str> = html
        .match_indices("<link rel=\"stylesheet\" href=\"/vendor/theme/")
        .map(|(i, m)| {
            let rest = &html[i + m.len() - "/vendor/theme/".len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    let expected: Vec<String> = styles()
        .iter()
        .map(|s| format!("/{}/{s}", release_dir()))
        .collect();
    assert_eq!(
        linked, expected,
        "ui/index.html must link the pinned release's styles in order"
    );

    let root_start = html.find(":root {").expect("page :root block");
    let root = &html[root_start..root_start + html[root_start..].find('}').unwrap()];
    for line in root.lines() {
        let code = line.split("/*").next().unwrap();
        assert!(
            !code.contains('#') && !code.contains("rgb"),
            "ui/index.html :root copies a colour by hand instead of using a theme token: {line}"
        );
    }
    for hand_copied in [
        "rgba(233, 113, 95",
        "rgba(240, 169, 74",
        "rgba(92, 200, 184",
        "rgba(23, 37, 51",
    ] {
        assert!(
            !html.contains(hand_copied),
            "ui/index.html copies {hand_copied}…) by hand"
        );
    }
}

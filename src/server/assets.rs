//! Static UI assets embedded in the server binary.

use axum::{
    Router,
    response::{Html, IntoResponse},
    routing::get,
};

use super::SharedStore;

pub(crate) const UI_HTML: &str = include_str!("../../ui/index.html");
pub(crate) const COMPONENTS_JS: &str = include_str!("../../ui/quipu-components.js");
pub(crate) const GRAPH_CANVAS_JS: &str = include_str!("../../ui/graph-canvas.js");
pub(crate) const DATALINKS_JS: &str = include_str!("../../ui/datalinks.js");
// Vendored, not fetched: the UI must render on an air-gapped deploy.
pub(crate) const THREE_JS: &str = include_str!("../../ui/vendor/three.module.min.js");
// CodeMirror 5.65.16 (MIT, ui/vendor/codemirror.LICENSE), byte-for-byte from the
// npm tarball; the SPARQL mode is appended so the editor is one request.
pub(crate) const CODEMIRROR_JS: &str = concat!(
    include_str!("../../ui/vendor/codemirror.js"),
    "\n",
    include_str!("../../ui/vendor/codemirror-sparql.js")
);
pub(crate) const CODEMIRROR_CSS: &str = include_str!("../../ui/vendor/codemirror.css");

/// The shared control-page theme release pinned by `ui/theme.pin.json`, copied
/// unchanged into `ui/vendor/theme/<release>/` and served from this origin.
/// Changing the pin means a new folder name here, in the routes and in the page.
macro_rules! theme_release {
    () => {
        "0.16.0-0f96e5647cad"
    };
}
/// The release name, for the drift tests.
#[cfg(test)]
pub(crate) const THEME_RELEASE: &str = theme_release!();
pub(crate) const THEME_TOKENS_CSS: &str = include_str!(concat!(
    "../../ui/vendor/theme/",
    theme_release!(),
    "/tokens.css"
));
pub(crate) const THEME_CSS: &str = include_str!(concat!(
    "../../ui/vendor/theme/",
    theme_release!(),
    "/theme.css"
));

/// The UI and its vendored assets. These handlers already lived here; the
/// routes did not, which made this the one server submodule whose caller had
/// to know its URL space.
pub(crate) fn routes() -> Router<SharedStore> {
    Router::new()
        .route("/", get(ui))
        .route("/ui", get(ui))
        .route("/quipu-components.js", get(components_js))
        .route("/graph-canvas.js", get(graph_canvas_js))
        .route("/datalinks.js", get(datalinks_js))
        .route("/vendor/three.module.min.js", get(three_js))
        .route("/vendor/codemirror.js", get(codemirror_js))
        .route("/vendor/codemirror.css", get(codemirror_css))
        .route(
            concat!("/vendor/theme/", theme_release!(), "/tokens.css"),
            get(theme_tokens_css),
        )
        .route(
            concat!("/vendor/theme/", theme_release!(), "/theme.css"),
            get(theme_css),
        )
}

pub(crate) async fn ui() -> Html<&'static str> {
    Html(UI_HTML)
}

macro_rules! javascript_asset {
    ($name:ident, $body:ident) => {
        pub(crate) async fn $name() -> impl IntoResponse {
            (
                [(axum::http::header::CONTENT_TYPE, "application/javascript")],
                $body,
            )
        }
    };
}

javascript_asset!(components_js, COMPONENTS_JS);
javascript_asset!(graph_canvas_js, GRAPH_CANVAS_JS);
javascript_asset!(datalinks_js, DATALINKS_JS);
javascript_asset!(three_js, THREE_JS);
javascript_asset!(codemirror_js, CODEMIRROR_JS);

macro_rules! css_asset {
    ($name:ident, $body:ident) => {
        pub(crate) async fn $name() -> impl IntoResponse {
            ([(axum::http::header::CONTENT_TYPE, "text/css")], $body)
        }
    };
}

css_asset!(codemirror_css, CODEMIRROR_CSS);
css_asset!(theme_tokens_css, THEME_TOKENS_CSS);
css_asset!(theme_css, THEME_CSS);

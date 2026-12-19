use super::{SharedStore, auth_guard, process_pool, scoped_reads};
use axum::Router;

/// The protection stack around [`super::api_routes`], innermost first: worker-pool
/// proxying, then the scoped-read guard, then authentication. A proxied worker
/// request therefore cannot bypass the scoped guard, and the guard only ever
/// sees authenticated identity evidence.
pub(super) fn protected_app(
    routes: Router<SharedStore>,
    workers: &process_pool::ProcessPool,
    scoped_profile: Option<(quipu::read_authorization::profile::ScopedReadConfig, String)>,
    scoped_source: SharedStore,
    auth: auth_guard::Config,
) -> Router<SharedStore> {
    auth_guard::layer(
        scoped_reads::guard(
            process_pool::route(routes, workers),
            scoped_profile,
            scoped_source,
        ),
        auth,
    )
}

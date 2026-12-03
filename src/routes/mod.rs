//! HTTP routes. UI text is Dutch; code is English.

mod account;
mod admin;
mod bonus;
mod home;
mod pool;
mod predict;
mod rules;
mod team;

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Router, middleware};
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::{GovernorError, GovernorLayer};
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

use crate::error::AppError;
use crate::net::{ClientIpKeyExtractor, require_admin_network};
use crate::state::AppState;

const CSS: &str = include_str!("../../static/dartpijl.css");
const JS: &str = include_str!("../../static/dartpijl.js");

/// A short hash of the stylesheet and script. Templates link to
/// `/static/dartpijl.css?v=<this>`, so a browser fetches the new files right
/// after an update instead of keeping a stale copy from its cache.
pub fn asset_version() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        // FNV-1a: stable across builds and platforms, unlike `DefaultHasher`.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in CSS.bytes().chain(JS.bytes()) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{:08x}", hash >> 32)
    });
    &VERSION
}

/// Versioned asset URLs can be cached for good; a bare URL (an old page, a
/// bookmark) is revalidated every time.
fn asset_cache_control(query: Option<&str>) -> &'static str {
    let versioned = query
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("v=")))
        .is_some_and(|v| v == asset_version());
    if versioned {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// Only our own files; no inline scripts, no frames, forms only to us.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                   font-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; \
                   base-uri 'none'; object-src 'none'";

/// Barlow Condensed (SIL Open Font License, see static/fonts/OFL.txt),
/// shipped inside the binary so no external font service is needed.
const FONTS: &[(&str, &[u8])] = &[
    (
        "barlow-condensed-latin-600-normal.woff2",
        include_bytes!("../../static/fonts/barlow-condensed-latin-600-normal.woff2"),
    ),
    (
        "barlow-condensed-latin-700-normal.woff2",
        include_bytes!("../../static/fonts/barlow-condensed-latin-700-normal.woff2"),
    ),
    (
        "barlow-condensed-latin-800-normal.woff2",
        include_bytes!("../../static/fonts/barlow-condensed-latin-800-normal.woff2"),
    ),
];
const FONT_LICENSE: &str = include_str!("../../static/fonts/OFL.txt");

pub fn router(state: AppState) -> Router {
    let secure = state.config.cookie_secure;
    // Only the POSTs of login and registration are limited, per client IP:
    // a burst of 10, then one attempt every 3 seconds. Colleagues behind one
    // office IP can all still load the pages.
    let governor = GovernorConfigBuilder::default()
        .period(Duration::from_secs(3))
        .burst_size(10)
        .key_extractor(ClientIpKeyExtractor {
            trusted_proxies: Arc::new(state.config.trusted_proxies.clone()),
        })
        .finish()
        .map(Arc::new);
    let Some(governor) = governor else {
        unreachable!("rate limit quota is a non-zero constant");
    };
    let limiter = governor.limiter().clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            limiter.retain_recent();
        }
    });
    let rate_limit = GovernorLayer::new(governor).error_handler(|err| match err {
        GovernorError::TooManyRequests { .. } => (
            StatusCode::TOO_MANY_REQUESTS,
            "Te veel pogingen. Wacht even en probeer het opnieuw.",
        )
            .into_response(),
        other => AppError::Other(anyhow::anyhow!("rate limiter: {other}")).into_response(),
    });

    let auth_routes = Router::new()
        .route(
            "/login",
            get(account::login_form).merge(post(account::login).layer(rate_limit.clone())),
        )
        .route(
            "/invite/{token}",
            get(account::register_form).merge(post(account::register).layer(rate_limit.clone())),
        )
        .route(
            "/wachtwoord/{token}",
            get(account::reset_form).merge(post(account::reset).layer(rate_limit)),
        );

    let admin_routes = Router::new()
        .route("/", get(admin::dashboard))
        .route("/deelnemers", get(admin::participants))
        .route("/invites", post(admin::create_invite))
        .route("/invites/{id}/intrekken", post(admin::revoke_invite))
        .route("/deelnemers/{id}/wachtwoord", post(admin::reset_link))
        .route("/deelnemers/{id}/verwijderen", post(admin::delete_user))
        .route(
            "/toernooi",
            get(admin::setup::tournament_form).post(admin::setup::save_tournament),
        )
        .route(
            "/import",
            get(admin::setup::import_form).post(admin::setup::import),
        )
        .route("/import/bestand", post(admin::setup::import_file))
        .route(
            "/import/ingebouwd/{slug}",
            post(admin::setup::import_builtin),
        )
        .route("/spelers", get(admin::players::list))
        .route("/spelers/{id}", post(admin::players::update))
        .route(
            "/scoring",
            get(admin::scoring::form).post(admin::scoring::save),
        )
        .route("/bonus", get(admin::bonus::list))
        .route("/bonus/nieuw", post(admin::bonus::create))
        .route("/bonus/{id}", post(admin::bonus::set_answer))
        .route("/bonus/{id}/verwijderen", post(admin::bonus::delete))
        .route("/export", get(admin::export::index))
        .route("/export/{file}", get(admin::export::download))
        .route("/sync", get(admin::sync::show).post(admin::sync::run))
        .route("/inlogpogingen", get(admin::logins::show))
        .route("/uitslagen", get(admin::results::list))
        .route("/uitslagen/{id}", post(admin::results::save))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_admin_network,
        ));

    let app = Router::new()
        .route("/", get(home::index))
        .route("/team", get(team::show).post(team::save))
        .route("/bonus", get(bonus::show).post(bonus::save))
        .route("/voorspellen", get(predict::show).post(predict::save))
        .route("/spelers", get(pool::players))
        .route("/deelnemer/{id}", get(pool::participant))
        .route("/schema", get(pool::bracket))
        .route("/uitleg", get(rules::show))
        .route("/healthz", get(healthz))
        .route("/static/dartpijl.css", get(stylesheet))
        .route("/static/fonts/{file}", get(font))
        .route("/static/dartpijl.js", get(script))
        .route("/logout", post(account::logout))
        .merge(auth_routes)
        .nest("/admin", admin_routes)
        .fallback(|| async { AppError::NotFound })
        .layer(middleware::from_fn_with_state(
            state.config.cookie_secure,
            crate::csrf::middleware,
        ))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state);
    // HSTS only when the site runs behind HTTPS (secure cookies).
    if secure {
        app.layer(SetResponseHeaderLayer::if_not_present(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        ))
    } else {
        app
    }
}

async fn healthz(axum::extract::State(state): axum::extract::State<AppState>) -> Response {
    match sqlx::query_scalar!("SELECT 1").fetch_one(&state.db).await {
        Ok(_) => (StatusCode::OK, "ok").into_response(),
        Err(err) => {
            tracing::error!(error = ?err, "health check failed");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable").into_response()
        }
    }
}

async fn script(axum::extract::RawQuery(query): axum::extract::RawQuery) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, asset_cache_control(query.as_deref())),
        ],
        JS,
    )
        .into_response()
}

async fn stylesheet(axum::extract::RawQuery(query): axum::extract::RawQuery) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, asset_cache_control(query.as_deref())),
        ],
        CSS,
    )
        .into_response()
}

async fn font(axum::extract::Path(file): axum::extract::Path<String>) -> Response {
    if file == "OFL.txt" {
        return (
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            FONT_LICENSE,
        )
            .into_response();
    }
    match FONTS.iter().find(|(name, _)| *name == file) {
        Some((_, bytes)) => (
            [
                (header::CONTENT_TYPE, "font/woff2"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            *bytes,
        )
            .into_response(),
        None => AppError::NotFound.into_response(),
    }
}

/// `2.0` → `2`, `1.25` → `1,25` (Dutch decimal comma).
pub(crate) fn format_number(value: f64) -> String {
    // Round to cents for display; `+ 0.0` turns -0 (e.g. an empty sum) into 0.
    let rounded = (value * 100.0).round() / 100.0 + 0.0;
    format!("{rounded}").replace('.', ",")
}

/// Render an Askama template into an HTML response.
pub(crate) fn render<T: askama::Template>(template: &T) -> Result<Response, AppError> {
    Ok(axum::response::Html(template.render()?).into_response())
}

#[cfg(test)]
mod tests {
    use super::format_number;

    #[test]
    fn numbers_in_dutch_notation() {
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(12.5), "12,5");
        assert_eq!(format_number(0.1 + 0.2), "0,3");
        assert_eq!(format_number(60.0), "60");
    }
}

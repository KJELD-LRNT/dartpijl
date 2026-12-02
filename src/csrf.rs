//! CSRF protection via the double-submit cookie pattern.
//!
//! A middleware makes sure every visitor has a random `dartpijl_csrf` cookie and
//! exposes it as the [`CsrfToken`] extension. Every form renders it as a
//! hidden `csrf` field and every POST handler calls [`CsrfToken::verify`].

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};

use crate::auth::random_token;
use crate::error::AppError;

pub const CSRF_COOKIE: &str = "dartpijl_csrf";

#[derive(Debug, Clone)]
pub struct CsrfToken(pub String);

impl CsrfToken {
    pub fn value(&self) -> &str {
        &self.0
    }

    /// Compare the submitted form value with the cookie in constant time.
    pub fn verify(&self, submitted: &str) -> Result<(), AppError> {
        let a = self.0.as_bytes();
        let b = submitted.as_bytes();
        let equal =
            a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0;
        if equal && !a.is_empty() {
            Ok(())
        } else {
            Err(AppError::Csrf)
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CsrfToken {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CsrfToken>()
            .cloned()
            .ok_or_else(|| AppError::Other(anyhow::anyhow!("CSRF middleware not installed")))
    }
}

/// Middleware that issues the CSRF cookie when it is missing. The state is
/// whether the cookie gets the `Secure` flag.
pub async fn middleware(State(secure): State<bool>, mut req: Request, next: Next) -> Response {
    let jar = CookieJar::from_headers(req.headers());
    let existing = jar
        .get(CSRF_COOKIE)
        .map(|c| c.value().to_owned())
        .filter(|v| v.len() == 64);
    let (token, is_new) = match existing {
        Some(token) => (token, false),
        None => (random_token(), true),
    };
    req.extensions_mut().insert(CsrfToken(token.clone()));
    let mut response = next.run(req).await;
    if is_new {
        let cookie = Cookie::build((CSRF_COOKIE, token))
            .path("/")
            .http_only(true)
            .secure(secure)
            .same_site(SameSite::Strict)
            .build();
        if let Ok(value) = HeaderValue::from_str(&cookie.to_string()) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_matches_only_identical_tokens() {
        let token = CsrfToken("a".repeat(64));
        assert!(token.verify(&"a".repeat(64)).is_ok());
        assert!(token.verify(&"b".repeat(64)).is_err());
        assert!(token.verify("").is_err());
        assert!(CsrfToken(String::new()).verify("").is_err());
    }
}

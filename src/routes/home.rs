use askama::Template;
use axum::response::Response;

use super::render;
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    name: &'a str,
}

pub async fn index(CurrentUser(user): CurrentUser, csrf: CsrfToken) -> AppResult<Response> {
    render(&HomePage {
        user: Some(&user),
        csrf: csrf.value(),
        name: &user.name,
    })
}

//! Who a request comes from, and what a form has in it.

use super::User;
use crate::{
    App,
    crypto::{same, undisguise},
    error::{ApiFail, Fail, Res},
};
use axum::{
    Form,
    extract::{FromRequest, FromRequestParts, Multipart, Request, multipart::MultipartError},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use std::sync::Arc;

/// Only addresses on this site, so that a crafted link can't send someone elsewhere after sign-in.
pub fn safe_next(next: &str) -> &str {
    let ok = next.starts_with('/') && !next.starts_with("//") && !next.contains(['\\', '\r', '\n', '\t']);
    if ok { next } else { "/" }
}

pub fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

impl FromRequestParts<Arc<App>> for User {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        match app.session_user(&parts.headers).await {
            Ok(Some(u)) => app.allow(u.id).map(|_| u).map_err(IntoResponse::into_response),
            Ok(None) => {
                // A lost form can't be sent again after signing in, so only pages come back to where they were.
                let next = if parts.method == "GET" { parts.uri.path_and_query().map_or("/", |p| p.as_str()) } else { "/" };
                let to = format!("/login?next={}", encode(next));
                // Part of a page can't be replaced with the sign-in page; the whole page has to go there.
                if parts.headers.contains_key("hx-request") {
                    return Err((StatusCode::UNAUTHORIZED, [("hx-redirect", to)]).into_response());
                }
                Err(Redirect::to(&to).into_response())
            }
            Err(e) => Err(e.into_response()),
        }
    }
}

pub struct Admin(pub User);

impl FromRequestParts<Arc<App>> for Admin {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        let u = User::from_request_parts(parts, app).await?;
        u.needs_admin().map(|_| Admin(u)).map_err(IntoResponse::into_response)
    }
}

/// Someone calling the API with a key. Cookies are ignored there on purpose: a browser sends
/// cookies on its own, which would let other sites make requests in the person's name.
pub struct KeyUser(pub User);

impl FromRequestParts<Arc<App>> for KeyUser {
    type Rejection = ApiFail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiFail> {
        let (u, writes) = app.key_user(&parts.headers).await?.ok_or_else(|| Fail::new(401, "A valid API key is required."))?;
        app.allow(u.id)?;
        if parts.method != "GET" && !writes {
            return Err(Fail::new(403, "This key can only read.").into());
        }
        Ok(KeyUser(u))
    }
}

/// The same, for an administrator.
pub struct KeyAdmin(pub User);

impl FromRequestParts<Arc<App>> for KeyAdmin {
    type Rejection = ApiFail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiFail> {
        let KeyUser(u) = KeyUser::from_request_parts(parts, app).await?;
        u.needs_admin()?;
        Ok(KeyAdmin(u))
    }
}

/// Fields of a submitted form.
#[derive(Default)]
pub struct Fields(pub Vec<(String, String)>);

impl Fields {
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(n, _)| n == name).map_or("", |(_, v)| v.trim())
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n == name)
    }

    pub fn number(&self, name: &str) -> Res<i64> {
        self.get(name).parse().map_err(|_| Fail::bad("That form is incomplete. Reload the page and try again."))
    }
}

pub fn from_here(app: &App, headers: &HeaderMap) -> bool {
    headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_none_or(|o| o == app.cfg.origin())
}

pub fn check_csrf(app: &App, headers: &HeaderMap, user: &User, sent: &str) -> Res<()> {
    if !from_here(app, headers) || user.csrf.is_empty() || !undisguise(sent).is_some_and(|s| same(&user.csrf, &s)) {
        return Err(Fail::new(403, "This page has expired. Go back, reload it and try again."));
    }
    Ok(())
}

/// A form from this site's own page. Building one proves that, so a handler can't receive a form
/// without the check having passed.
pub struct Posted {
    pub user: User,
    pub form: Fields,
    /// Sent by htmx, which wants only the changed part of the page back.
    pub part: bool,
    pub back: String,
}

impl FromRequest<Arc<App>> for Posted {
    type Rejection = Response;
    async fn from_request(req: Request, app: &Arc<App>) -> Result<Self, Response> {
        let (mut parts, body) = req.into_parts();
        let user = User::from_request_parts(&mut parts, app).await?;
        let headers = parts.headers.clone();
        let list = Form::<Vec<(String, String)>>::from_request(Request::from_parts(parts, body), app).await;
        let form = Fields(list.map_err(IntoResponse::into_response)?.0);
        let sent = headers.get("x-csrf").and_then(|v| v.to_str().ok()).unwrap_or(form.get("csrf"));
        check_csrf(app, &headers, &user, sent).map_err(IntoResponse::into_response)?;
        let back = headers.get(header::REFERER).and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix(&app.cfg.origin()));
        let back = safe_next(back.unwrap_or("/")).to_string();
        Ok(Posted { user, form, part: headers.contains_key("hx-request"), back })
    }
}

impl Posted {
    pub fn admin(self) -> Res<Self> {
        self.user.needs_admin().map(|_| self)
    }

    /// Back to the page the form was on.
    pub fn done(&self) -> Response {
        Redirect::to(&self.back).into_response()
    }
}

/// Reads a form with a file in it. The usual check can't read that kind, so it's done here.
/// Returns the other fields and the file.
pub async fn upload(app: &App, headers: &HeaderMap, u: &User, mut form: Multipart) -> Res<(Fields, Vec<u8>)> {
    let bad = |e: MultipartError| Fail::bad("The file didn't arrive whole. It can be up to 20 MB.").detail(e);
    let (mut fields, mut file) = (vec![], vec![]);
    while let Some(f) = form.next_field().await.map_err(bad)? {
        match (f.name().unwrap_or("").to_string(), f.file_name().is_some()) {
            (_, true) => file = f.bytes().await.map_err(bad)?.to_vec(),
            (name, false) => fields.push((name, f.text().await.map_err(bad)?)),
        }
    }
    let fields = Fields(fields);
    check_csrf(app, headers, u, fields.get("csrf"))?;
    Ok((fields, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    pub(super) fn next_stays_on_this_site() {
        for bad in ["https://evil.test", "//evil.test", "/\\evil.test", "/\t/evil.test", "", "javascript:alert(1)"] {
            assert_eq!(safe_next(bad), "/", "{bad}");
        }
        assert_eq!(safe_next("/calendar?x=2"), "/calendar?x=2");
    }
}

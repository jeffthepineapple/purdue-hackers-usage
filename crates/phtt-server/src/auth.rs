use axum::extract::{FromRequestParts, Query, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, COOKIE, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use phtt_core::consts::{CLI_CLIENT_ID, DEVICE_TOKEN_PREFIX};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::error::ApiError;
use crate::tokens::{self, cookie, ct_eq, hash_token, set_cookie};
use crate::{dashboard, now_ms, Shared};

pub const SESSION_COOKIE: &str = "phtt_session";
const OAUTH_COOKIE: &str = "phtt_oauth";
const SESSION_TTL_S: i64 = 30 * 24 * 3600;
const OAUTH_TTL_S: i64 = 600;
pub const CSRF_HEADER: &str = "x-requested-with";
pub const CSRF_VALUE: &str = "phtt";

/// A request authenticated by a device token.
pub struct DeviceAuth {
    pub device_id: String,
    pub user_id: String,
}

/// A request authenticated by the `phtt_session` cookie. State-changing methods also passed
/// the CSRF check.
pub struct SessionUser {
    pub user_id: String,
}

pub fn bearer_device_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    token.starts_with(DEVICE_TOKEN_PREFIX).then_some(token)
}

pub async fn authenticate_device(
    state: &Shared,
    headers: &HeaderMap,
) -> Result<DeviceAuth, ApiError> {
    let token = bearer_device_token(headers)
        .ok_or_else(|| ApiError::unauthorized("missing device token"))?;
    let hash = hash_token(token);
    let row = state
        .db
        .call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT id, user_id FROM devices WHERE token_hash = ?1 AND revoked = 0",
                    [hash],
                    |r| {
                        Ok(DeviceAuth {
                            device_id: r.get(0)?,
                            user_id: r.get(1)?,
                        })
                    },
                )
                .optional()?)
        })
        .await?;
    row.ok_or_else(|| ApiError::unauthorized("device token is invalid or revoked"))
}

impl FromRequestParts<Shared> for DeviceAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Shared,
    ) -> Result<Self, Self::Rejection> {
        authenticate_device(state, &parts.headers).await
    }
}

impl FromRequestParts<Shared> for SessionUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Shared,
    ) -> Result<Self, Self::Rejection> {
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            check_csrf(state, &parts.headers)?;
        }
        let hash =
            session_hash(&parts.headers).ok_or_else(|| ApiError::unauthorized("signed out"))?;
        let now = now_ms();
        let user_id = state
            .db
            .call(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT user_id FROM sessions WHERE token_hash = ?1 AND expires_ms > ?2",
                        params![hash, now],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?)
            })
            .await?;
        user_id
            .map(|user_id| SessionUser { user_id })
            .ok_or_else(|| ApiError::unauthorized("signed out"))
    }
}

fn session_hash(headers: &HeaderMap) -> Option<String> {
    let header = headers.get(COOKIE)?.to_str().ok()?;
    let token = cookie(header, SESSION_COOKIE)?;
    token
        .starts_with(tokens::SESSION_TOKEN_PREFIX)
        .then(|| hash_token(token))
}

/// Cookie-authenticated writes must come from our own pages. Browsers send a custom header
/// cross-origin only after a CORS preflight, which this server never approves.
pub fn check_csrf(state: &Shared, headers: &HeaderMap) -> Result<(), ApiError> {
    let marked = headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok()) == Some(CSRF_VALUE);
    let origin_ok = headers
        .get(ORIGIN)
        .is_none_or(|o| o.to_str().ok() == Some(state.config.public_url.as_str()));
    if marked && origin_ok {
        Ok(())
    } else {
        Err(ApiError::forbidden("cross-site request refused"))
    }
}

pub fn upsert_user(conn: &Connection, id: &str, name: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO users(id, name, public, created_ms) VALUES (?1, ?2, 0, ?3)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name",
        params![id, name, now_ms()],
    )?;
    Ok(())
}

/// Creates a session and returns its token. Expired sessions are swept on the way.
fn create_session(conn: &Connection, user_id: &str) -> rusqlite::Result<String> {
    let token = tokens::new_session_token();
    let now = now_ms();
    conn.execute("DELETE FROM sessions WHERE expires_ms <= ?1", [now])?;
    conn.execute(
        "INSERT INTO sessions(token_hash, user_id, expires_ms) VALUES (?1, ?2, ?3)",
        params![hash_token(&token), user_id, now + SESSION_TTL_S * 1000],
    )?;
    Ok(token)
}

fn session_cookie(state: &Shared, token: &str) -> String {
    set_cookie(
        SESSION_COOKIE,
        token,
        "/",
        SESSION_TTL_S,
        state.config.secure_cookies(),
    )
}

/// `GET /oauth/web.json`: the dashboard's OAuth Client ID Metadata Document.
pub async fn client_metadata(State(state): State<Shared>) -> Response {
    let c = &state.config;
    let doc = json!({
        "client_id": c.web_client_id(),
        "client_name": "Purdue Hackers Usage",
        "client_uri": format!("{}/", c.public_url),
        "redirect_uris": [c.redirect_uri()],
        "grant_types": ["authorization_code"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "scope": "openid profile",
    });
    ([(CACHE_CONTROL, "public, max-age=300")], Json(doc)).into_response()
}

/// `GET /oauth/cli.json`: the collector's OAuth Client ID Metadata Document. Its URL is the CLI's
/// compiled-in `client_id`, so the document names that constant and shares its origin, which ID
/// requires of `client_uri`, instead of following `PUBLIC_URL`.
pub async fn cli_client_metadata() -> Response {
    let origin = url::Url::parse(CLI_CLIENT_ID)
        .expect("CLI_CLIENT_ID is a URL")
        .origin()
        .ascii_serialization();
    let doc = json!({
        "client_id": CLI_CLIENT_ID,
        "client_name": "Purdue Hackers Usage CLI",
        "client_uri": format!("{origin}/"),
        "grant_types": ["urn:ietf:params:oauth:grant-type:device_code"],
        "token_endpoint_auth_method": "none",
        "scope": "openid profile",
    });
    ([(CACHE_CONTROL, "public, max-age=300")], Json(doc)).into_response()
}

/// `GET /auth/login`: starts authorization code + PKCE with ID.
pub async fn login(State(state): State<Shared>) -> Result<Response, ApiError> {
    let c = &state.config;
    let csrf_state = tokens::random_b64(24);
    let nonce = tokens::random_b64(24);
    let verifier = tokens::random_b64(32);
    let mut url = url::Url::parse(&format!("{}/oauth2/authorize", c.id_issuer))
        .map_err(ApiError::internal)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &c.web_client_id())
        .append_pair("redirect_uri", &c.redirect_uri())
        .append_pair("scope", "openid profile")
        .append_pair("state", &csrf_state)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &tokens::pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    // Base64url never contains '.', so the three values split back unambiguously.
    let flow = format!("{csrf_state}.{nonce}.{verifier}");
    Ok((
        StatusCode::FOUND,
        [
            (LOCATION, url.to_string()),
            (
                SET_COOKIE,
                set_cookie(
                    OAUTH_COOKIE,
                    &flow,
                    "/auth",
                    OAUTH_TTL_S,
                    c.secure_cookies(),
                ),
            ),
            (CACHE_CONTROL, "no-store".to_string()),
        ],
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct UserInfo {
    sub: String,
    picture: Option<String>,
}

#[cfg(test)]
mod picture_tests {
    use super::trusted_picture;

    #[test]
    fn accepts_only_identity_picture_hosts() {
        assert!(trusted_picture("https://id.purduehackers.com/avatar/a.svg").is_some());
        assert!(
            trusted_picture("https://example.public.blob.vercel-storage.com/avatars/a.webp")
                .is_some()
        );
        for value in [
            "http://id.purduehackers.com/a",
            "https://id.purduehackers.com.evil.test/a",
            "https://user@id.purduehackers.com/a",
            "https://127.0.0.1/a",
        ] {
            assert!(trusted_picture(value).is_none());
        }
    }
}

fn trusted_picture(raw: &str) -> Option<&str> {
    let url = url::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && raw.len() <= 2048
        && (host == "id.purduehackers.com" || host.ends_with(".public.blob.vercel-storage.com")))
    .then_some(raw)
}

/// `GET /auth/callback`: exchanges the code, verifies the ID token, and starts a session.
pub async fn callback(
    State(state): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Result<Response, ApiError> {
    let c = &state.config;
    let flow = headers
        .get(COOKIE)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| cookie(h, OAUTH_COOKIE))
        .ok_or_else(|| ApiError::bad_request("sign-in expired, start again"))?;
    let mut parts = flow.split('.');
    let (Some(want_state), Some(nonce), Some(verifier), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ApiError::bad_request("sign-in expired, start again"));
    };
    if q.error.is_some() {
        return Err(ApiError::bad_request("sign-in was not completed"));
    }
    let (Some(code), Some(got_state)) = (q.code, q.state) else {
        return Err(ApiError::bad_request("missing code or state"));
    };
    if !ct_eq(&got_state, want_state) {
        return Err(ApiError::bad_request("state mismatch, start again"));
    }

    let client_id = c.web_client_id();
    let redirect_uri = c.redirect_uri();
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier),
    ];
    let resp = state
        .http
        .post(format!("{}/oauth2/token", c.id_issuer))
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "ID token exchange failed");
            ApiError::new(StatusCode::BAD_GATEWAY, "identity provider unavailable")
        })?;
    if !resp.status().is_success() {
        tracing::warn!(status = %resp.status(), "ID rejected the code exchange");
        return Err(ApiError::unauthorized("sign-in was rejected, start again"));
    }
    let token_response = resp.json::<TokenResponse>().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "identity provider returned invalid tokens",
        )
    })?;
    let id_token = token_response.id_token.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "identity provider returned no id_token",
        )
    })?;
    let claims = state.ids.verify(&id_token, &client_id, Some(nonce)).await?;
    let picture = if let Some(access_token) = token_response.access_token {
        match state
            .http
            .get(format!("{}/oauth2/userinfo", c.id_issuer))
            .bearer_auth(access_token)
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => response
                .json::<UserInfo>()
                .await
                .ok()
                .filter(|info| info.sub == claims.sub)
                .map(|info| {
                    info.picture
                        .and_then(|url| trusted_picture(&url).map(str::to_owned))
                }),
            _ => None,
        }
    } else {
        None
    };

    let token = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            upsert_user(&tx, &claims.sub, &claims.name)?;
            match picture {
                Some(Some(picture)) => {
                    tx.execute("INSERT INTO user_pictures(user_id, url) VALUES (?1, ?2) ON CONFLICT(user_id) DO UPDATE SET url = excluded.url", params![claims.sub, picture])?;
                }
                Some(None) => {
                    tx.execute("DELETE FROM user_pictures WHERE user_id = ?1", [&claims.sub])?;
                }
                None => {}
            }
            let token = create_session(&tx, &claims.sub)?;
            tx.commit()?;
            Ok(token)
        })
        .await?;
    let mut headers = HeaderMap::new();
    headers.insert(LOCATION, "/".parse().expect("static header"));
    headers.append(
        SET_COOKIE,
        session_cookie(&state, &token)
            .parse()
            .map_err(ApiError::internal)?,
    );
    headers.append(
        SET_COOKIE,
        set_cookie(OAUTH_COOKIE, "", "/auth", 0, c.secure_cookies())
            .parse()
            .map_err(ApiError::internal)?,
    );
    Ok((StatusCode::FOUND, headers).into_response())
}

/// `POST /auth/logout`. Idempotent: clears the cookie whether or not the session still exists.
pub async fn logout(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    check_csrf(&state, &headers)?;
    if let Some(hash) = session_hash(&headers) {
        state
            .db
            .call(move |conn| {
                Ok(conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?)
            })
            .await?;
    }
    let clear = set_cookie(SESSION_COOKIE, "", "/", 0, state.config.secure_cookies());
    Ok((StatusCode::NO_CONTENT, [(SET_COOKIE, clear)]).into_response())
}

#[derive(Deserialize)]
pub struct DevLogin {
    name: String,
}

/// `POST /auth/dev-login`, mounted only with `PHTT_DEV_LOGIN=1` on a loopback `PUBLIC_URL`.
pub async fn dev_login(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<DevLogin>,
) -> Result<Response, ApiError> {
    check_csrf(&state, &headers)?;
    let name = body.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(ApiError::bad_request("name must be 1 to 64 characters"));
    }
    let (token, me) = state
        .db
        .call(move |conn| {
            let id = format!("dev:{name}");
            let tx = conn.transaction()?;
            upsert_user(&tx, &id, &name)?;
            let token = create_session(&tx, &id)?;
            let me = dashboard::load_me(&tx, &id)?;
            tx.commit()?;
            Ok((token, me))
        })
        .await?;
    Ok(([(SET_COOKIE, session_cookie(&state, &token))], Json(me)).into_response())
}

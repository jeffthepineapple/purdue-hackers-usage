#![allow(dead_code)] // Shared by the tests and the mock_id example, which each use a subset.
//! A stand-in for Purdue Hackers ID: an Ed25519 JWKS, an authorization endpoint that approves
//! at once, a token endpoint (authorization code with PKCE, and device code), and `/mint` for
//! handing out signed id_tokens. Test and local development use only.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const KID: &str = "mock-key-1";

#[derive(Clone)]
pub struct MockId {
    pub issuer: String,
    inner: Arc<Inner>,
}

struct Inner {
    issuer: String,
    key: SigningKey,
    /// Identity the authorization endpoint signs in as: (sub, name).
    browser_user: Mutex<(String, String)>,
    codes: Mutex<HashMap<String, Grant>>,
}

struct Grant {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    nonce: Option<String>,
    sub: String,
    name: String,
}

pub fn random_key() -> SigningKey {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).expect("random seed");
    SigningKey::from_bytes(&seed)
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Compact JWS over `header` and `claims`, signed with `key`.
pub fn sign(header: &Value, claims: &Value, key: &SigningKey) -> String {
    let signing_input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let sig = key.sign(signing_input.as_bytes());
    format!("{signing_input}.{}", b64(&sig.to_bytes()))
}

impl MockId {
    pub async fn start(addr: SocketAddr) -> MockId {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .expect("bind mock ID");
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let inner = Arc::new(Inner {
            issuer: issuer.clone(),
            key: random_key(),
            browser_user: Mutex::new(("browser-user".into(), "Browser User".into())),
            codes: Mutex::new(HashMap::new()),
        });
        let app = Router::new()
            .route("/jwks", get(jwks))
            .route("/oauth2/authorize", get(authorize))
            .route("/oauth2/token", post(token))
            .route("/oauth2/userinfo", get(userinfo))
            .route("/device/code", post(device_code))
            .route("/mint", get(mint))
            .with_state(inner.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.expect("mock ID serve") });
        MockId { issuer, inner }
    }

    pub fn key(&self) -> &SigningKey {
        &self.inner.key
    }

    pub fn header(&self) -> Value {
        json!({ "alg": "EdDSA", "kid": KID, "typ": "JWT" })
    }

    /// Valid id_token claims for `sub` addressed to `aud`.
    pub fn claims(&self, sub: &str, name: &str, aud: &str) -> Value {
        self.inner.claims(sub, name, aud)
    }

    pub fn mint(&self, sub: &str, name: &str, aud: &str) -> String {
        sign(
            &self.header(),
            &self.claims(sub, name, aud),
            &self.inner.key,
        )
    }

    pub fn set_browser_user(&self, sub: &str, name: &str) {
        *self.inner.browser_user.lock().unwrap() = (sub.into(), name.into());
    }
}

impl Inner {
    fn claims(&self, sub: &str, name: &str, aud: &str) -> Value {
        let now = now_s();
        json!({
            "iss": self.issuer, "sub": sub, "aud": aud, "azp": aud, "name": name,
            "email": "someone@example.org", "iat": now, "exp": now + 600,
        })
    }

    fn id_token(&self, claims: Value) -> String {
        sign(
            &json!({ "alg": "EdDSA", "kid": KID, "typ": "JWT" }),
            &claims,
            &self.key,
        )
    }
}

async fn jwks(State(s): State<Arc<Inner>>) -> Json<Value> {
    let x = b64(s.key.verifying_key().as_bytes());
    Json(
        json!({ "keys": [ { "kty": "OKP", "crv": "Ed25519", "x": x, "kid": KID, "alg": "EdDSA", "use": "sig" } ] }),
    )
}

async fn authorize(
    State(s): State<Arc<Inner>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let field = |k: &str| q.get(k).cloned().unwrap_or_default();
    if field("response_type") != "code"
        || field("code_challenge_method") != "S256"
        || field("code_challenge").is_empty()
    {
        return (StatusCode::BAD_REQUEST, "bad authorize request").into_response();
    }
    let code = b64(&random_key().to_bytes()[..16]);
    let (sub, name) = s.browser_user.lock().unwrap().clone();
    s.codes.lock().unwrap().insert(
        code.clone(),
        Grant {
            client_id: field("client_id"),
            redirect_uri: field("redirect_uri"),
            challenge: field("code_challenge"),
            nonce: q.get("nonce").cloned(),
            sub,
            name,
        },
    );
    let mut to = url::Url::parse(&field("redirect_uri")).expect("redirect_uri");
    to.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &field("state"));
    (StatusCode::FOUND, [(header::LOCATION, to.to_string())]).into_response()
}

async fn token(State(s): State<Arc<Inner>>, Form(f): Form<HashMap<String, String>>) -> Response {
    let field = |k: &str| f.get(k).cloned().unwrap_or_default();
    let fail = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    match field("grant_type").as_str() {
        "authorization_code" => {
            let Some(g) = s.codes.lock().unwrap().remove(&field("code")) else {
                return fail("invalid_grant");
            };
            let verified = b64(&Sha256::digest(field("code_verifier").as_bytes())) == g.challenge;
            if !verified
                || g.client_id != field("client_id")
                || g.redirect_uri != field("redirect_uri")
            {
                return fail("invalid_grant");
            }
            let mut claims = s.claims(&g.sub, &g.name, &g.client_id);
            if let Some(nonce) = g.nonce {
                claims["nonce"] = json!(nonce);
            }
            Json(json!({ "access_token": "mock", "token_type": "Bearer", "expires_in": 600, "id_token": s.id_token(claims) }))
                .into_response()
        }
        "urn:ietf:params:oauth:grant-type:device_code" => {
            let (sub, name) = s.browser_user.lock().unwrap().clone();
            let claims = s.claims(&sub, &name, &field("client_id"));
            Json(json!({ "access_token": "mock", "token_type": "Bearer", "expires_in": 600, "id_token": s.id_token(claims) }))
                .into_response()
        }
        _ => fail("unsupported_grant_type"),
    }
}

async fn userinfo(State(s): State<Arc<Inner>>) -> Json<Value> {
    let (sub, _) = s.browser_user.lock().unwrap().clone();
    Json(json!({ "sub": sub, "picture": "https://id.purduehackers.com/avatar/test.svg" }))
}

async fn device_code(State(s): State<Arc<Inner>>) -> Json<Value> {
    Json(json!({
        "device_code": "mock-device-code", "user_code": "MOCK-CODE",
        "verification_uri": format!("{}/device", s.issuer),
        "verification_uri_complete": format!("{}/device?user_code=MOCK-CODE", s.issuer),
        "expires_in": 600, "interval": 1,
    }))
}

/// `GET /mint?sub=&name=&aud=`: a signed id_token, for pairing with curl.
async fn mint(State(s): State<Arc<Inner>>, Query(q): Query<HashMap<String, String>>) -> String {
    let get = |k: &str, d: &str| q.get(k).cloned().unwrap_or_else(|| d.to_string());
    let aud = get("aud", phtt_core::consts::CLI_CLIENT_ID);
    s.id_token(s.claims(&get("sub", "dev-user"), &get("name", "Dev User"), &aud))
}

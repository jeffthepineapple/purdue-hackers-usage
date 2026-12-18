#![allow(dead_code)] // Each integration test binary uses a different subset.

pub mod mock_id;
pub mod mock_upstream;

use std::collections::HashMap;

use phtt_core::consts::CLI_CLIENT_ID;
use phtt_server::{serve, AppState, Config, Db};
use reqwest::header::{COOKIE, LOCATION, SET_COOKIE};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::oneshot;

pub use mock_id::MockId;

pub struct TestServer {
    pub base: String,
    pub http: reqwest::Client,
    pub mock: MockId,
    _dir: TempDir,
    _stop: oneshot::Sender<()>,
}

pub struct Paired {
    pub device_id: String,
    pub token: String,
}

impl TestServer {
    pub async fn start() -> TestServer {
        TestServer::start_with(HashMap::new()).await
    }

    /// Starts with extra environment settings on top of the test defaults.
    pub async fn start_with(extra: HashMap<&str, String>) -> TestServer {
        let mock = MockId::start("127.0.0.1:0".parse().unwrap()).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let mut env: HashMap<&str, String> = HashMap::from([
            ("PUBLIC_URL", base.clone()),
            (
                "DATABASE_PATH",
                dir.path().join("phtt.db").display().to_string(),
            ),
            ("ID_ISSUER", mock.issuer.clone()),
            ("PHTT_DEV_LOGIN", "1".into()),
        ]);
        env.extend(extra);
        let config = Config::from_lookup(|k| env.get(k).cloned()).unwrap();
        let db = Db::open(&config.database_path, 4).unwrap();
        let state = AppState::new(config, db).unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(serve(listener, state, async move {
            let _ = stopped.await;
        }));
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        TestServer {
            base,
            http,
            mock,
            _dir: dir,
            _stop: stop,
        }
    }

    pub fn req(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base))
    }

    /// A cookie-authenticated request that passes the CSRF check.
    pub fn session(&self, method: Method, path: &str, cookie: &str) -> RequestBuilder {
        self.req(method, path)
            .header(COOKIE, cookie)
            .header("X-Requested-With", "phtt")
    }

    pub fn device(&self, method: Method, path: &str, token: &str) -> RequestBuilder {
        self.req(method, path).bearer_auth(token)
    }

    pub async fn pair_with(&self, id_token: &str) -> Response {
        self.req(Method::POST, "/api/pair")
            .json(&json!({ "id_token": id_token, "device_name": "test-box", "platform": "linux", "cli_version": "0.1.0" }))
            .send()
            .await
            .unwrap()
    }

    pub async fn pair(&self, sub: &str) -> Paired {
        let res = self
            .pair_with(&self.mock.mint(sub, sub, CLI_CLIENT_ID))
            .await;
        assert_eq!(res.status(), StatusCode::OK);
        let body: Value = res.json().await.unwrap();
        Paired {
            device_id: body["device_id"].as_str().unwrap().into(),
            token: body["device_token"].as_str().unwrap().into(),
        }
    }

    /// Signs in through the real browser flow against the mock ID. Returns the session cookie.
    pub async fn login(&self, sub: &str) -> String {
        self.mock.set_browser_user(sub, sub);
        let start = self.req(Method::GET, "/auth/login").send().await.unwrap();
        assert_eq!(start.status(), StatusCode::FOUND);
        let oauth_cookie = cookie_pair(&start, "phtt_oauth").expect("flow cookie");
        let authorize = start.headers()[LOCATION].to_str().unwrap().to_string();
        let back = self.http.get(&authorize).send().await.unwrap();
        assert_eq!(back.status(), StatusCode::FOUND);
        let callback = back.headers()[LOCATION].to_str().unwrap().to_string();
        let done = self
            .http
            .get(&callback)
            .header(COOKIE, &oauth_cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(
            done.status(),
            StatusCode::FOUND,
            "{}",
            done.text().await.unwrap()
        );
        assert_eq!(done.headers()[LOCATION], "/");
        cookie_pair(&done, "phtt_session").expect("session cookie")
    }

    pub async fn ingest(&self, token: &str, body: Value) -> Response {
        self.device(Method::POST, "/api/ingest", token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    pub async fn get_json(&self, path: &str, cookie: &str) -> Value {
        let res = self
            .session(Method::GET, path, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "GET {path}");
        res.json().await.unwrap()
    }
}

/// `name=value` from a response's `Set-Cookie` headers.
pub fn cookie_pair(res: &Response, name: &str) -> Option<String> {
    res.headers().get_all(SET_COOKIE).iter().find_map(|v| {
        let pair = v.to_str().ok()?.split(';').next()?.trim();
        (pair.starts_with(&format!("{name}=")) && pair.len() > name.len() + 1)
            .then(|| pair.to_string())
    })
}

pub fn now_ms() -> i64 {
    mock_id::now_s() * 1000
}

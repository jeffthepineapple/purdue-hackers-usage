#![allow(dead_code)]
//! Stand-ins for GitHub's GraphQL API and a WakaTime share link. Each serves whatever per-day
//! values the test last set, so a test can raise a count and watch the server notice.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

pub const SHARE_PATH: &str = "/share/@ada/1a2b3c4d-1111-2222-3333-444455556666.json";

#[derive(Clone)]
pub struct MockUpstream {
    pub origin: String,
    days: Arc<Mutex<Days>>,
}

#[derive(Default)]
struct Days {
    github: Vec<(String, i64)>,
    wakatime: Vec<(String, i64)>,
}

impl MockUpstream {
    pub async fn start() -> MockUpstream {
        let days = Arc::new(Mutex::new(Days::default()));
        let app = Router::new()
            .route("/graphql", post(graphql))
            .route(SHARE_PATH, get(share))
            .with_state(days.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        MockUpstream { origin, days }
    }

    pub fn share_url(&self) -> String {
        format!("{}{SHARE_PATH}", self.origin)
    }

    pub fn set_github(&self, day: &str, count: i64) {
        set(&mut self.days.lock().unwrap().github, day, count);
    }

    pub fn set_wakatime(&self, day: &str, seconds: i64) {
        set(&mut self.days.lock().unwrap().wakatime, day, seconds);
    }
}

fn set(days: &mut Vec<(String, i64)>, day: &str, value: i64) {
    days.retain(|(d, _)| d != day);
    days.push((day.into(), value));
}

async fn graphql(State(days): State<Arc<Mutex<Days>>>, Json(body): Json<Value>) -> Json<Value> {
    if body["variables"]["login"] == "ghost" {
        return Json(json!({ "data": { "user": null }, "errors": [{ "type": "NOT_FOUND" }] }));
    }
    let days: Vec<Value> = days
        .lock()
        .unwrap()
        .github
        .iter()
        .map(|(date, count)| json!({ "date": date, "contributionCount": count }))
        .collect();
    Json(
        json!({ "data": { "user": { "contributionsCollection": { "contributionCalendar": {
        "weeks": [{ "contributionDays": days }],
    } } } } }),
    )
}

async fn share(State(days): State<Arc<Mutex<Days>>>) -> Json<Value> {
    let data: Vec<Value> = days
        .lock()
        .unwrap()
        .wakatime
        .iter()
        .map(|(date, seconds)| json!({ "range": { "date": date }, "grand_total": { "total_seconds": seconds } }))
        .collect();
    Json(json!({ "data": data }))
}

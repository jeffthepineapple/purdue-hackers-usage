#![allow(dead_code)]
//! A stand-in for GitHub's API. It serves whatever per-day counts and public events the test last
//! set, so a test can raise a count or push an event and watch the server notice.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

#[derive(Clone)]
pub struct MockUpstream {
    pub origin: String,
    days: Arc<Mutex<Days>>,
}

#[derive(Default)]
struct Days {
    github: Vec<(String, i64)>,
    events: Vec<Value>,
}

impl MockUpstream {
    pub async fn start() -> MockUpstream {
        let days = Arc::new(Mutex::new(Days::default()));
        let app = Router::new()
            .route("/graphql", post(graphql))
            .route("/users/{login}/events/public", get(events))
            .with_state(days.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        MockUpstream { origin, days }
    }

    pub fn set_events(&self, events: Vec<Value>) {
        self.days.lock().unwrap().events = events;
    }

    pub fn set_github(&self, day: &str, count: i64) {
        set(&mut self.days.lock().unwrap().github, day, count);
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

async fn events(State(days): State<Arc<Mutex<Days>>>) -> Json<Value> {
    Json(Value::Array(days.lock().unwrap().events.clone()))
}

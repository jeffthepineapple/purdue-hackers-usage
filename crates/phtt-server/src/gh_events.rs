//! Live GitHub activity from the public events feed: pushes, pull requests, reviews, issues,
//! comments, releases and new repos. Each event keeps only its kind, a count and its time. Repo
//! names, branches, messages and URLs are dropped on the way in.
//!
//! The feed lags GitHub by a minute or so. Conditional requests make an idle poll free.

use std::collections::HashMap;
use std::time::Duration;

use chrono::DateTime;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;
use rusqlite::params;
use serde_json::Value;

use crate::{now_ms, Shared};

const KEEP_MS: i64 = 2 * 86_400_000;
const MAX_PUSH: i64 = 1_000;

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub what: &'static str,
    pub n: i64,
    pub at_ms: i64,
}

/// The events worth showing, with GitHub's own ids so a repeat poll adds nothing.
pub fn parse_events(body: &Value) -> Vec<Event> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e["id"].as_str()?.to_owned();
            let at_ms = DateTime::parse_from_rfc3339(e["created_at"].as_str()?)
                .ok()?
                .timestamp_millis();
            let p = &e["payload"];
            let action = p["action"].as_str().unwrap_or("");
            let (what, n) = match e["type"].as_str()? {
                "PushEvent" => {
                    let n = p["distinct_size"]
                        .as_i64()
                        .or_else(|| p["size"].as_i64())
                        .or_else(|| p["commits"].as_array().map(|c| c.len() as i64))
                        .unwrap_or(1);
                    ("push", n.min(MAX_PUSH))
                }
                "PullRequestEvent" if action == "opened" => ("pr_opened", 1),
                "PullRequestEvent" if action == "closed" && p["pull_request"]["merged"] == true => {
                    ("pr_merged", 1)
                }
                "PullRequestReviewEvent" if action == "created" => ("review", 1),
                "IssuesEvent" if action == "opened" => ("issue", 1),
                "IssueCommentEvent" | "CommitCommentEvent" if action != "deleted" => ("comment", 1),
                "ReleaseEvent" if action == "published" => ("release", 1),
                "CreateEvent" if p["ref_type"] == "repository" => ("repo", 1),
                _ => return None,
            };
            (n > 0).then_some(Event { id, what, n, at_ms })
        })
        .collect()
}

/// Polls every linked login on an interval until shutdown.
pub async fn poll_loop(state: Shared) {
    let Some(token) = state.config.github_token.clone() else {
        return;
    };
    let mut stop = state.shutdown.subscribe();
    let every = Duration::from_secs(state.config.github_events_poll_secs);
    let mut etags: HashMap<String, String> = HashMap::new();
    let mut wait = every.min(Duration::from_secs(10));
    loop {
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
        wait = every;
        let cutoff = now_ms() - KEEP_MS;
        let links: Vec<(String, String)> = state
            .db
            .call(move |conn| {
                conn.execute("DELETE FROM github_events WHERE at_ms < ?1", [cutoff])?;
                Ok(conn
                    .prepare("SELECT user_id, ref FROM activity_links WHERE kind = 'github'")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap_or_default();
        etags.retain(|id, _| links.iter().any(|(u, _)| u == id));
        for (user_id, login) in links {
            poll_user(&state, &token, &mut etags, user_id, &login, cutoff).await;
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                _ = stop.changed() => return,
            }
        }
    }
}

async fn poll_user(
    state: &Shared,
    token: &str,
    etags: &mut HashMap<String, String>,
    user_id: String,
    login: &str,
    cutoff: i64,
) {
    let mut req = state
        .http
        .get(format!(
            "{}/users/{login}/events/public",
            state.config.github_api
        ))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json");
    if let Some(tag) = etags.get(&user_id) {
        req = req.header(IF_NONE_MATCH, tag);
    }
    let response = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "GitHub events request failed");
            return;
        }
    };
    if response.status() == StatusCode::NOT_MODIFIED {
        return;
    }
    if !response.status().is_success() {
        tracing::warn!(status = %response.status(), "GitHub events request rejected");
        return;
    }
    let tag = response
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let Ok(body) = response.json::<Value>().await else {
        return;
    };
    let events: Vec<Event> = parse_events(&body)
        .into_iter()
        .filter(|e| e.at_ms >= cutoff)
        .collect();
    let id = user_id.clone();
    let stored = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            for e in &events {
                tx.execute(
                    "INSERT OR IGNORE INTO github_events(user_id, event_id, what, n, at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, e.id, e.what, e.n, e.at_ms],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await;
    if stored.is_ok() {
        if let Some(tag) = tag {
            etags.insert(user_id, tag);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keeps_only_the_events_worth_showing() {
        let at = "2026-05-01T12:00:00Z";
        let body = json!([
            { "id": "1", "type": "PushEvent", "created_at": at, "payload": { "size": 3, "distinct_size": 2 } },
            { "id": "2", "type": "PullRequestEvent", "created_at": at, "payload": { "action": "opened" } },
            { "id": "3", "type": "PullRequestEvent", "created_at": at, "payload": { "action": "closed", "pull_request": { "merged": true } } },
            { "id": "4", "type": "PullRequestEvent", "created_at": at, "payload": { "action": "closed", "pull_request": { "merged": false } } },
            { "id": "5", "type": "WatchEvent", "created_at": at, "payload": { "action": "started" } },
            { "id": "6", "type": "PushEvent", "created_at": at, "payload": { "size": 1, "distinct_size": 0 } },
            { "id": "7", "type": "CreateEvent", "created_at": at, "payload": { "ref_type": "branch" } },
            { "id": "8", "type": "CreateEvent", "created_at": at, "payload": { "ref_type": "repository" } },
            { "id": "9", "type": "IssueCommentEvent", "created_at": "bad", "payload": { "action": "created" } },
        ]);
        let events = parse_events(&body);
        let got: Vec<(&str, &str, i64)> = events
            .iter()
            .map(|e| (e.id.as_str(), e.what, e.n))
            .collect();
        assert_eq!(
            got,
            [
                ("1", "push", 2),
                ("2", "pr_opened", 1),
                ("3", "pr_merged", 1),
                ("8", "repo", 1)
            ]
        );
    }
}

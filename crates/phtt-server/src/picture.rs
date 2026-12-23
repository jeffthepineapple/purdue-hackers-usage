//! Profile pictures members upload, used in place of the one from Purdue Hackers ID.

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use crate::auth::SessionUser;
use crate::dashboard::load_me;
use crate::error::ApiError;
use crate::tokens::random_b64;
use crate::Shared;

/// The dashboard sends a 256 pixel square, which is far smaller than this.
pub const MAX_BYTES: usize = 256 * 1024;

/// SQL for the picture URL of `user`, a column holding a user id. An upload wins over ID's picture.
pub fn url_sql(user: &str) -> String {
    format!(
        "COALESCE((SELECT '/api/public/picture/' || id FROM custom_pictures WHERE user_id = {user}),
                  (SELECT url FROM user_pictures WHERE user_id = {user}))"
    )
}

/// The image type by its leading bytes. SVG is refused because it can carry script.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// `PUT /api/me/picture`: the body is the image itself. Returns the same shape as `GET /api/me`.
pub async fn upload(
    State(state): State<Shared>,
    user: SessionUser,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    let bytes = body.map_err(|e| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => {
            ApiError::new(e.status(), "picture must be 256 KB or smaller")
        }
        status => ApiError::new(status, e.body_text()),
    })?;
    let mime = sniff(&bytes)
        .ok_or_else(|| ApiError::bad_request("picture must be a PNG, JPEG or WebP image"))?;
    let me = state
        .db
        .call(move |conn| {
            // A new id every time, so the picture can be cached forever.
            conn.execute(
                "INSERT INTO custom_pictures(user_id, id, mime, bytes) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(user_id) DO UPDATE SET id = excluded.id, mime = excluded.mime, bytes = excluded.bytes",
                params![user.user_id, random_b64(16), mime, &bytes[..]],
            )?;
            Ok(load_me(conn, &user.user_id)?)
        })
        .await?;
    Ok(Json(me))
}

/// `DELETE /api/me/picture`: back to the picture from Purdue Hackers ID.
pub async fn remove(
    State(state): State<Shared>,
    user: SessionUser,
) -> Result<Json<Value>, ApiError> {
    let me = state
        .db
        .call(move |conn| {
            conn.execute(
                "DELETE FROM custom_pictures WHERE user_id = ?1",
                [&user.user_id],
            )?;
            Ok(load_me(conn, &user.user_id)?)
        })
        .await?;
    Ok(Json(me))
}

/// `GET /api/public/picture/{id}`. Ids are random, and only leaderboard members' are listed.
pub async fn show(
    State(state): State<Shared>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let found: Option<(String, Vec<u8>)> = state
        .db
        .call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT mime, bytes FROM custom_pictures WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?)
        })
        .await?;
    let (mime, bytes) = found.ok_or_else(ApiError::not_found)?;
    Ok((
        [
            (CONTENT_TYPE, mime.as_str()),
            (CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::sniff;

    #[test]
    fn only_raster_images_pass() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        for bad in [
            &b"<svg onload=alert(1)>"[..],
            b"RIFF\0\0\0\0WAVE",
            b"RIFF",
            b"",
        ] {
            assert_eq!(sniff(bad), None);
        }
    }
}

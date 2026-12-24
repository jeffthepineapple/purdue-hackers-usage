# API contract

Shared by `phtt-server` (implements), `phtt` (collector, calls), and `web/` (dashboard, calls).
Rust wire types live in `crates/phtt-core/src/wire.rs`. All bodies are JSON. Errors are
`{"error": "message"}` with a 4xx or 5xx status. Token counts are non-negative integers.
Timestamps are milliseconds since the Unix epoch (`*_ms`).

## Identity

Sign-in is Purdue Hackers ID (`https://id.purduehackers.com/api/auth`), an OIDC provider that
supports the device grant and OAuth Client ID Metadata Documents (CIMD). No client registration
is needed. A client's `client_id` is the HTTPS URL of a JSON document ID fetches.

| Client | client_id | Grant | Document |
|---|---|---|---|
| CLI | `https://tokens.phack.sh/oauth/cli.json` | device code | served by `phtt-server` |
| Dashboard | `{PUBLIC_URL}/oauth/web.json` | authorization code + PKCE | served by `phtt-server` |

CIMD rules learned from ID: the document must be served as `application/json`; `client_id` inside
it must equal its own URL; `client_uri`, `logo_uri` and every other URL must share the origin of
`client_id`.

### Pairing a device (CLI)

1. `POST https://id.purduehackers.com/api/auth/device/code` with
   `{"client_id": CLI_CLIENT_ID, "scope": "openid profile"}`. Response:
   `device_code`, `user_code`, `verification_uri`, `verification_uri_complete`, `expires_in`, `interval`.
2. Show the user `verification_uri_complete` (or the URI plus `user_code`) and open it in a browser.
3. Poll `POST https://id.purduehackers.com/api/auth/oauth2/token` every `interval` seconds with
   `grant_type=urn:ietf:params:oauth:grant-type:device_code`, `device_code`, `client_id`.
   Handle `authorization_pending`, `slow_down` (add 5 seconds), `access_denied`, `expired_token`.
4. The success response carries an `id_token` (a JWT, because `openid` is requested).
5. `POST {server}/api/pair` with that `id_token`. The server verifies it and returns a device token.
   The CLI then discards every ID token. ID is used only at pairing.

The server verifies the `id_token` with the ID JWKS (`https://id.purduehackers.com/api/auth/jwks`):
signature, `iss == https://id.purduehackers.com/api/auth`, `aud` contains the CLI client id, `exp`
in the future. It takes `sub` as the user id and `name` for display. ID signs id tokens with
**EdDSA (Ed25519)**; its JWKS holds OKP/Ed25519 keys. Available claims: `sub iss aud exp iat sid
azp name picture given_name family_name email email_verified`. The server never stores the email.
Endpoints derive from the issuer: `{issuer}/jwks`, `{issuer}/oauth2/token`, `{issuer}/oauth2/authorize`.

## Endpoints

Auth column: **none**, **device** (`Authorization: Bearer phtt_dt_...`), **session** (cookie
`phtt_session`, HttpOnly, SameSite=Lax, Secure when `PUBLIC_URL` is https).

### Collector

| Method and path | Auth | Purpose |
|---|---|---|
| `POST /api/pair` | none | Body `PairRequest`. Verifies the ID token, upserts the user, creates a device. Returns `PairResponse`. 401 on a bad token. |
| `POST /api/ingest` | device | Body `IngestRequest` (at most 500 records). Upserts each record by `(device_id, event_id)`, updates per-agent source health and the device's `last_seen_ms`. Returns `{"accepted": n}`. 401 when the device was revoked, which tells the collector to stop. 413 over 500 records. |
| `GET /api/ping` | device | Returns `{"ok": true}`. Used by `phtt doctor`. |
| `DELETE /api/device` | device | Revokes the calling device (used by `phtt uninstall`). Usage rows stay unless `?purge=1`. 204. |

Server-side validation on ingest: reject a record whose `ts_ms` is more than 24 hours in the future;
clamp nothing silently; ignore `event_id` longer than 64 characters; drop records whose agent
is unknown. Token fields above 2^53 are rejected so dashboard JavaScript stays exact.

### Browser session

| Method and path | Auth | Purpose |
|---|---|---|
| `GET /auth/login` | none | Starts the authorization-code + PKCE flow with ID. Stores state in a short-lived cookie. 302 to ID. |
| `GET /auth/callback` | none | Exchanges the code, verifies the ID token, upserts the user, sets `phtt_session`, 302 to `/`. |
| `POST /auth/logout` | session | Deletes the session. |
| `GET /oauth/web.json` | none | CIMD document for the dashboard client. `redirect_uris` = `{PUBLIC_URL}/auth/callback`. |
| `GET /healthz` | none | `{"ok": true}`. |

### Dashboard data

All require **session** unless noted.

`GET /api/prices` is public. It returns the most recent OpenRouter model price snapshot as
`{"updated_ms": 0, "models": [{"id": "openai/example", "canonical_slug": null,
"input": 0.000001, "output": 0.000002, "cache_read": null, "cache_write": null}]}`.
Rates are USD per token; null cache rates are unknown. The server refreshes the snapshot on
startup and every six hours, retaining the last successful snapshot on failure. An empty
catalog has `updated_ms: null`. Dashboard costs use current rates for historical usage and
are estimates, not bills. Unmatched models and usage with unknown cache rates are excluded.
No usage or user data is sent to OpenRouter.

`GET /api/me`
```json
{ "user": { "id": "...", "name": "Ada", "handle": "ada", "public": false, "github": "ada" } }
```
401 when signed out. `github` is the linked account name, when there is one.
`picture` is the user's Purdue Hackers ID profile image URL when available. The server retrieves it
from ID's user-info endpoint at browser sign-in. Only leaderboard members' pictures are public.
Browsers load pictures directly from Purdue Hackers ID or its public image storage provider.

`PUT /api/me/picture` replaces it with an upload. The body is the image: PNG, JPEG or WebP, at most
256 KB (400 for another type, 413 when larger). `DELETE /api/me/picture` goes back to the one from ID.
Both return the same shape as `GET /api/me`. An uploaded `picture` is a path on this server,
`/api/public/picture/{id}`, which needs no auth and changes with every upload.

`PATCH /api/me` body `{ "public": true, "handle": "ada", "github": "ada" }`
(all optional). `handle` is 2 to 32 characters of `a-z 0-9 - _`, unique. Public means the user appears on the leaderboard and the live board.
`github` is a public GitHub username. An empty string unlinks it and deletes its days. 400 on malformed input,
409 when the account is already linked to another user, 503 when the server has no `GITHUB_TOKEN`. Returns the same shape as `GET /api/me`.
The claim is self-reported and unverified, and the first user to claim an account keeps it.

`PUT /api/me/profile` replaces the caller's profile settings. Every field is required. 204, or 4xx on a bad value.
```json
{ "visibility": "public", "bio": "I build things", "link": "https://ada.dev", "accent": "yellow",
  "sections": ["stats", "badges", "year", "models", "agents"], "pins": ["streak-2"] }
```
`visibility` is `public`, `members` (anyone signed in) or `private` (only the owner), and is `private` until set. It is separate from being on the leaderboard.
`bio` is at most 280 characters and may hold line breaks. `link` is an http or https address of at most 200 bytes. Either may be empty.
`accent` is `yellow`, `orange`, `pink`, `periwinkle`, `blue`, `teal` or `lime`. `sections` lists the sections to show, in order.
`pins` holds up to 4 badges as `family-level`. The page shows one badge per family at the level reached, so a pin follows its family's upgrades and shows once the family has a level.

### Coding time (WakaTime-compatible)
Editor plugins that speak the WakaTime heartbeat protocol can report here instead of wakatime.com. Nothing is sent to WakaTime.

The collector's `phtt setup` writes `api_url` and `api_key` (the device token) into `~/.wakatime.cfg`, or `$WAKATIME_HOME/.wakatime.cfg`, unless `--no-coding-time` is given. A config that already has another `api_url` or `api_key` is left alone. `phtt uninstall` removes only the lines it wrote.
```ini
[settings]
api_url = https://tokens.phack.sh/api/coding
api_key = phtt_dt_...
```
Recording is off until the user turns it on. `PATCH /api/coding` (signed in) with `{ "enabled": true }` turns it on and `false` off. Heartbeats while it is off still get a 2xx so plugins do not retry, but nothing is kept. `GET /api/coding` returns `{ "api_url", "enabled", "last_ms" }`.

`POST /api/coding/users/current/heartbeats` and `.../heartbeats.bulk` take WakaTime's request bodies and answer in its shapes. The device token is read from `Authorization: Basic base64(key)`, a bearer token, or `?api_key=`. 401 for a missing, unknown or revoked token.
Only each heartbeat's `time` is read. Entities, projects, languages and branches are dropped. The gap between consecutive heartbeats counts as coding when it is at most 15 minutes. Heartbeats more than 5 minutes ahead or 7 days behind the server clock, and repeats, add nothing.

`GET /api/activity` returns the user's linked commit counts and coding time for the last 365 days.
```json
{ "github":   { "configured": true, "link": { "account": "ada", "synced_ms": 0, "error": null }, "since_ms": 0, "total": 0, "days": [ { "day": "2026-12-01", "value": 3 } ] },
  "wakatime": { "configured": true, "link": null, "since_ms": 0, "total": 0, "days": [] } }
```
`value` is commits for `github` and seconds of coding for `wakatime`. `configured` is false when the server cannot sync that source. For `wakatime`, `link.synced_ms` is the last heartbeat time, or 0 before the first.

`DELETE /api/me` deletes the user, devices, usage, and sessions. 204.

`GET /api/stats?range=24h|7d|30d|all&agent=&model=&device=`
```json
{
  "range": "30d",
  "since_ms": 1760000000000,
  "totals": { "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0, "requests": 0 },
  "by_day":   [ { "day": "2026-12-01", "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 } ],
  "by_agent": [ { "agent": "codex", "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 } ],
  "by_model": [ { "provider": "openai", "model": "gpt-5.5", "agent": "codex", "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 } ],
  "by_host":  [ { "host": "t3", "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 } ]
}
```
`by_hour` holds the UTC hours 0 to 23 that have usage, as `{ "hour": 14, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 }`.
`by_day` uses UTC days, ascending, with zero-filled gaps for ranges other than `all`. A missing
bucket is summed as 0, and `requests` counts records. Arrays are sorted by total tokens descending
(except `by_day`). `by_model` is limited to 200 rows. A null provider, model, or host is returned as
JSON `null`.

`GET /api/devices`
```json
{ "devices": [ {
  "id": "dev_...", "name": "dill-laptop", "nickname": null, "platform": "linux", "cli_version": "0.1.0",
  "created_ms": 0, "last_seen_ms": 0, "revoked": false,
  "sources": [ { "agent": "codex", "state": "active", "last_event_ms": 0, "detail": null } ]
} ] }
```
`PATCH /api/devices/{id}` sets a private device nickname with `{"nickname":"My laptop"}`.
Nicknames have at most 80 characters and cannot contain control characters. An empty or
whitespace-only nickname clears it and restores the reported device name. Returns 204.
Only the device owner can change it.

`DELETE /api/devices/{id}` revokes the device (its token stops working) and keeps its usage. 204.
`DELETE /api/devices/{id}?purge=1` also deletes that device's usage rows. 204.

`GET /api/stream` (SSE, `text/event-stream`). Events:
- `event: usage` data `{ "agent": "codex", "provider": "openai", "model": "gpt-5.5", "ts_ms": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0 }` for every accepted record of this user, batched per ingest call.
- `event: device` data `{ "id": "dev_...", "last_seen_ms": 0 }` on every ingest call.
- A comment line `: keepalive` every 20 seconds.

`GET /api/leaderboard?range=7d|30d|all&by=tokens|coding|commits` (no auth)
```json
{ "range": "30d", "by": "tokens", "entries": [ { "handle": "ada", "total": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "coding_s": 0, "commits": 0, "profile": "public" } ] }
```
`profile` is `public` or `members` when others can open the profile, otherwise null.
Only users with `public = true` and a handle appear, and only those with a value above zero for the chosen `by`. At most 100 entries, ordered by `total` (tokens), `coding_s` (seconds of coding time) or `commits`, descending. Coding time and commits are self-reported.
Counts are self-reported by each collector and the dashboard says so.

### Public live data (no auth)

`GET /api/public/live` covers the last 15 minutes and lists only users who are public and have a handle. Times are rounded down to the minute. `Cache-Control: public, max-age=5`.
```json
{ "now_ms": 0, "window_minutes": 15, "feed_from_ms": 0, "active_users": 0, "active_devices": 0, "tokens": 0, "tokens_per_minute": 0, "requests": 0,
  "users": [ { "handle": "ada", "recent": 0, "total": 0, "model": "gpt-5.5", "last_ms": 0 } ],
  "feed":  [ { "handle": "ada", "kind": "tokens", "at_ms": 0, "model": "gpt-5.5", "tokens": 0 },
             { "handle": "ada", "kind": "github", "at_ms": 0, "delta": 2 } ] }
```
`feed.kind` is `tokens`, `github` or `wakatime` (new seconds of coding). A `github` row has `what` (`push`, `pr_opened`, `pr_merged`, `review`, `issue`, `comment`, `release` or `repo`) and `delta`, the commit count for a push and 1 otherwise. They come from the linked account's public events, so private repos never show. Only the kind, count and time are kept. `feed` is newest first with at most 300 events of each kind. `feed_from_ms` is the time from which it is complete, normally 15 minutes ago and later only when a kind hit its limit.

`GET /api/public/summary?range=24h|7d|30d|all` returns anonymous totals across everyone, opted in or not: `participants`, `totals`, `by_day` and the top 30 `by_model`. Cached for 30 seconds.

`GET /api/public/users/{handle}` is one member's profile, shown at `/u/{handle}`. The session is optional. 404 when the handle does not exist or the caller may not see it. Never cached.
```json
{ "handle": "ada", "mine": false, "picture": null, "bio": "", "link": "", "accent": "yellow",
  "sections": ["stats", "badges", "year", "models", "agents"], "pins": [], "joined_ms": 0, "rank": 1,
  "totals": { "input": 0, "output": 0, "cache_read": 0, "cache_write": 0, "requests": 0 },
  "commits": 0, "coding_s": 0, "active_days": 0, "best_day": 0, "streak": { "current": 0, "longest": 0 },
  "by_model": [ { "model": "gpt-5.5", "tokens": 0 } ], "by_agent": [ { "agent": "codex", "tokens": 0 } ],
  "days": { "tokens": [ { "day": "2026-12-01", "value": 0 } ], "github": [], "wakatime": [] },
  "badges": [ { "id": "streak", "value": 50, "tiers": [14, 45, 120, 365], "level": 2 } ] }
```
Totals are all time. `rank` is the place by tokens over 30 days, or null with none. `joined_ms` is rounded down to the UTC day. `by_model` holds the top 5, and `days` the last 371 days that have a value. `level` counts the `tiers` that `value` has reached. Badges are `tokens`, `best_day`, `streak` (longest, in days), `days` (days with usage), `models`, `agents`, `commits` and `coding` (seconds). They are computed from stored history on each request, so deleting usage can lower them. The linked GitHub account and the display name are not included.
Fields of a section missing from `sections` are left out: `rank`, `totals`, `commits`, `coding_s`, `active_days`, `best_day` and `streak` for `stats`; `badges` and `pins` for `badges`; `days`, `by_model` and `by_agent` for the rest. Without `stats`, each badge's `value` is null. The owner always gets everything, plus `visibility`.

`GET /api/public/activity` returns daily commit counts and coding seconds summed over users who are public with a handle, as `{ "github": { "since_ms": 0, "days": [...] }, "wakatime": { ... } }`.

### Embeds (no auth)

Any site can put these pages in an `iframe`. The builder at `/embed` writes the HTML. No other page can be framed.

| Address | Shows | Options |
| --- | --- | --- |
| `/embed/leaderboard` | top members | `by=tokens\|commits\|coding`, `range=7d\|30d\|all`, `rows=3\|5\|10` |
| `/embed/u/{handle}` | profile card | |
| `/embed/u/{handle}?show=badges` | earned badges | |
| `/embed/u/{handle}?show=calendar` | the past year | `data=tokens\|commits\|coding` |

All of them take `frame=line|pixel|double|window|none`, `theme=dark|light` and `color` (the profile accents). The first value is the default, except `range`, which is `30d`, and `rows`, which is `5`. Unknown values fall back to the default.
Embeds load data without the session, so they show a profile only while its visibility is `public`, and leave out hidden sections. A leaderboard embed refreshes once a minute.

## Storage (server, SQLite)

```sql
users(id TEXT PRIMARY KEY, name TEXT, handle TEXT UNIQUE, public INTEGER NOT NULL DEFAULT 0, created_ms INTEGER)
user_profiles(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE, visibility TEXT NOT NULL, bio TEXT NOT NULL, link TEXT NOT NULL, look TEXT NOT NULL)
devices(id TEXT PRIMARY KEY, user_id TEXT REFERENCES users ON DELETE CASCADE, name TEXT, platform TEXT,
        cli_version TEXT, token_hash TEXT UNIQUE, created_ms INTEGER, last_seen_ms INTEGER, revoked INTEGER DEFAULT 0)
device_nicknames(device_id TEXT PRIMARY KEY REFERENCES devices(id) ON DELETE CASCADE, nickname TEXT NOT NULL)
usage(device_id TEXT REFERENCES devices ON DELETE CASCADE, event_id TEXT, ts_ms INTEGER, agent TEXT,
      host TEXT, provider TEXT, model TEXT, input INTEGER, output INTEGER, cache_read INTEGER,
      cache_write INTEGER, reasoning INTEGER, PRIMARY KEY (device_id, event_id))
sources(device_id TEXT REFERENCES devices ON DELETE CASCADE, agent TEXT, state TEXT, last_event_ms INTEGER,
        detail TEXT, updated_ms INTEGER, PRIMARY KEY (device_id, agent))
sessions(token_hash TEXT PRIMARY KEY, user_id TEXT REFERENCES users ON DELETE CASCADE, expires_ms INTEGER)
```
Index `usage(ts_ms)` and `usage(device_id, ts_ms)`. Device and session tokens are 32 random bytes,
base64url, stored as SHA-256 only.

## Configuration (server environment)

| Variable | Default | Meaning |
|---|---|---|
| `PUBLIC_URL` | `http://127.0.0.1:8787` | Public origin of the server. Drives the CIMD `redirect_uris` and cookie flags. |
| `BIND` | `0.0.0.0:8787` | Listen address. |
| `DATABASE_PATH` | `./phtt.db` | SQLite file. |
| `PHTT_CLI_CLIENT_ID` | value in `phtt-core` | Expected `aud` of pairing ID tokens. |
| `ID_ISSUER` | value in `phtt-core` | Expected `iss`; JWKS and endpoints derive from it. |
| `GITHUB_TOKEN` | unset | A GitHub token with no scopes, used for the GraphQL contribution calendar and the public events feed. Without it GitHub linking returns 503. |
| `GITHUB_API_URL` | `https://api.github.com` | GitHub API base, for tests. |
| `ACTIVITY_POLL_SECS` | `900` | How often linked GitHub accounts' contribution calendars are re-read. |
| `GITHUB_EVENTS_POLL_SECS` | `60` | How often linked GitHub accounts' public events are read for the live feed. |

## Release artifacts (installer and `phtt update` contract)

Each GitHub release of `jeffthepineapple/purdue-hackers-usage` carries one archive per target and a
matching checksum file. Names follow cargo-dist conventions for the package `phtt`:

| Target | Archive |
|---|---|
| `x86_64-unknown-linux-gnu` | `phtt-x86_64-unknown-linux-gnu.tar.xz` |
| `aarch64-unknown-linux-gnu` | `phtt-aarch64-unknown-linux-gnu.tar.xz` |
| `x86_64-unknown-linux-musl` | `phtt-x86_64-unknown-linux-musl.tar.xz` |
| `x86_64-apple-darwin` | `phtt-x86_64-apple-darwin.tar.xz` |
| `aarch64-apple-darwin` | `phtt-aarch64-apple-darwin.tar.xz` |
| `x86_64-pc-windows-msvc` | `phtt-x86_64-pc-windows-msvc.zip` |

Each archive has `<archive>.sha256` beside it, whose content is `<hex>  <archive name>`. Inside an
archive there is one top-level directory named like the archive without its extension, holding
`phtt` (or `phtt.exe`). Release downloads use
`https://github.com/jeffthepineapple/purdue-hackers-usage/releases/latest/download/<archive>`.

Additional server variables: `CLIENT_IP_HEADER` (for example `X-Forwarded-For` behind Caddy) names the proxy header
that carries the client address, so per-IP rate limits work behind a proxy. `PHTT_DEV_LOGIN=1`
enables `POST /auth/dev-login` and is refused unless `PUBLIC_URL` is a loopback address.

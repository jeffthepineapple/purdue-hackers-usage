# Deploying the server

`phtt-server` is one binary with an embedded dashboard and a SQLite file. It needs one
persistent volume and one public https origin.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `PUBLIC_URL` | `http://127.0.0.1:8787` | Public origin of the server |
| `BIND` | `0.0.0.0:8787` | Listen address |
| `DATABASE_PATH` | `./phtt.db` | SQLite file (the image uses `/data/phtt.db`) |
| `PHTT_CLI_CLIENT_ID`, `ID_ISSUER` | built in | Only change these when testing against another identity provider |
| `GITHUB_TOKEN` | unset | Optional. A GitHub token with no scopes. Enables GitHub commit tracking. Without it, linking a GitHub account returns 503 and everything else works |
| `ACTIVITY_POLL_SECS` | `900` | Optional. How often linked GitHub accounts' contribution calendars are re-read |
| `GITHUB_EVENTS_POLL_SECS` | `60` | Optional. How often linked GitHub accounts' public events (pushes, PRs, reviews) are read for the live feed |

### Why `PUBLIC_URL` must be exact

`PUBLIC_URL` is the dashboard's OAuth identity. Purdue Hackers ID fetches
`{PUBLIC_URL}/oauth/web.json` to learn about the dashboard (the client id is that URL), and the
sign-in redirect goes back to `{PUBLIC_URL}/auth/callback`. Use the exact public https origin
with no trailing slash and no path. A mismatch makes sign-in fail with a redirect or client
metadata error. An https origin also turns on the `Secure` flag on the session cookie.

Production is `https://tokens.phack.sh`. The server serves the dashboard, the installers
(`/install.sh`, `/install.ps1`) and both client metadata documents from that one origin. The CLI's
compiled-in `client_id` is `https://tokens.phack.sh/oauth/cli.json`, so the hostname is part of the
product and moving it means shipping a new collector.

The separate [AGY tracker](https://jeffthepineapple.github.io/purdue-hackers-antigravity-usage/)
continues to use its own storage. Do not send `phtt` events or Purdue Hackers ID credentials to it.

## Docker

```sh
docker build -t phtt-server .
docker run -d --name phtt --restart unless-stopped \
  -p 8787:8787 \
  -v phtt-data:/data \
  -e PUBLIC_URL=https://tokens.example.com \
  phtt-server
curl -fsS http://127.0.0.1:8787/healthz
```

The container runs as a non-root user, keeps data in the `/data` volume, and has a healthcheck
that calls `/healthz`. Put a TLS-terminating proxy in front of it and set `PUBLIC_URL` to the
proxy's public origin. For local work without Docker, see "Development" in the README.

## Purdue Hackers server (`phack.sh`)

Production runs as the `p-tokens` project account on the shared Rocky Linux 9 server. The
[server guide](https://purduehackers.notion.site/server-guide) covers accounts and quotas.

1. An admin points Caddy at the service. `/etc/caddy/Caddyfile.d/p-tokens.caddyfile` must contain

   ```caddyfile
   tokens.phack.sh {
   	import common
   	reverse_proxy * http://127.0.0.1:18787
   }
   ```

2. `loginctl enable-linger p-tokens` keeps the user service running after logout.
3. Install Rust for `p-tokens` with rustup, clone this repository to `/proj/tokens/src`, then run
   `sudo -u p-tokens sh -c 'cd /proj/tokens/src && sh deploy/phack.sh'`. The script builds
   `phtt-server`, installs it to `/proj/tokens/bin`, installs `deploy/phtt-server.service` as a user
   unit, restarts it and checks `/healthz`. The server listens on `127.0.0.1:18787` only. The
   database is `/proj/tokens/data/phtt.db`.
4. Install `deploy/phtt-auto-deploy.sh` as `/proj/tokens/bin/phtt-auto-deploy.sh`, and install
   `deploy/phtt-auto-deploy.service` and `deploy/phtt-auto-deploy.timer` under
   `/proj/tokens/.config/systemd/user/`. Run `systemctl --user daemon-reload` and
   `systemctl --user enable --now phtt-auto-deploy.timer` as `p-tokens` with
   `XDG_RUNTIME_DIR=/run/user/30051`. The timer checks GitHub `main` approximately once per
   minute, builds new commits, and restarts the service after a successful build. It retries
   failed builds and leaves the old service running if the build fails. Only committed changes
   on `main` are deployed. Inspect failures with
   `journalctl --user -u phtt-auto-deploy.service`.

   The deploy runner and timer are installed separately from the checkout. After changing
   these three files, reinstall them and reload the user systemd daemon.

The server has no managed backups. Copy the database off the machine on a schedule, as below.

## Point shipped binaries at your server

The collector's default server is compiled in from `PHTT_SERVER_URL` when the release workflow
builds it. After the server is live:

1. In the GitHub repository go to Settings, Secrets and variables, Actions, Variables.
2. Add the repository variable `PHTT_SERVER_URL` with the same value as `PUBLIC_URL`.
3. Tag a release, for example `git tag v0.1.0 && git push origin v0.1.0`.

The release workflow refuses a tag build when the variable is missing, so a release can never
default to localhost. Running the workflow by hand (`workflow_dispatch`) builds without
publishing. Binaries that are already installed keep the URL they were built with, so users upgrade
with `phtt update` or by re-running the installer.

## Back up the SQLite file

Do not copy a live database file alone. Use SQLite's online backup, which is consistent while
the server runs.

Docker:

```sh
docker exec phtt sqlite3 /data/phtt.db ".backup /data/backup.db"
docker cp phtt:/data/backup.db ./phtt-$(date +%F).db
docker exec phtt rm /data/backup.db
```

Purdue Hackers server:

```sh
sudo -u p-tokens sqlite3 /proj/tokens/data/phtt.db ".backup /proj/tokens/data/backup.db"
scp -P 10022 <you>@phack.sh:/proj/tokens/data/backup.db ./phtt-$(date +%F).db
sudo -u p-tokens rm /proj/tokens/data/backup.db
```

To restore, stop the service, put the backup at `/proj/tokens/data/phtt.db`, and start it again.

## Setting `GITHUB_TOKEN` on the shared server

The unit reads `/proj/tokens/.config/phtt/server.env`, which is not in the repo. As `p-tokens`:

```sh
mkdir -p ~/.config/phtt && chmod 700 ~/.config/phtt
( umask 077; printf 'GITHUB_TOKEN=%s\n' 'ghp_yourtoken' > ~/.config/phtt/server.env )
systemctl --user restart phtt-server.service
```

Create the token at github.com/settings/tokens (classic, no scopes ticked) or a fine-grained token with no extra permissions.

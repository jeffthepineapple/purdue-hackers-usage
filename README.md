# Purdue Hackers Usage

A small background collector for coding agents. It reads the token usage your agents already
record on disk and reports only the numbers to a dashboard, so you can see usage live. Sign-in
is [Purdue Hackers ID](https://github.com/purduehackers/id), an OpenID Connect provider.

Supported agents: Codex, Claude Code, OMP and Pi. T3 Code is detected as a host that runs them.

The [AGY usage dashboard](https://jeffthepineapple.github.io/purdue-hackers-antigravity-usage/)
still shows community Antigravity usage. Its collector, totals, and leaderboard stay separate.

## Install

Linux and macOS:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://tokens.phack.sh/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://tokens.phack.sh/install.ps1 | iex
```

The installer puts `phtt` in `~/.local/bin` (Windows: `%LOCALAPPDATA%\phtokentracker\bin`), with no
sudo, after verifying the archive's SHA-256. It then runs `phtt setup`. Re-running it upgrades.

Shell installer options go after `sh -s --`:

```sh
curl ... | sh -s -- --no-setup                  # install only
curl ... | sh -s -- --version v0.1.0            # pin a release
curl ... | sh -s -- --dry-run                   # show what would happen
curl ... | sh -s -- --modify-path               # add the install dir to your shell profile
curl ... | sh -s -- -- --yes --backfill 30d     # arguments after the second -- go to `phtt setup`
```

On Windows the options are `-NoSetup`, `-DryRun`, `-Version`, and `-ModifyPath`, or the matching
environment variables described at the top of `install.ps1`.

## Commands

| Command | What it does |
|---|---|
| `phtt setup` | Pair this device with your ID account and install the background collector |
| `phtt run` | Run the collector in the foreground |
| `phtt status` | Show collector and per-agent source state |
| `phtt preview` | Print the records that would be sent, without sending |
| `phtt sources` | List the agent histories found on this machine |
| `phtt pause`, `phtt resume` | Stop and restart reporting |
| `phtt doctor` | Diagnose configuration, credentials and server reachability |
| `phtt hook config <codex\|claude-code>` | Print an optional completion hook for an agent |
| `phtt update` | Upgrade to the latest release. `--check` only looks, `--auto on\|off` controls the daily automatic update by the background collector |
| `phtt uninstall` | Remove the collector and revoke this device |

Run `phtt <command> --help` for flags.

### Add completion hooks

Start the collector with `phtt setup` or `phtt run`. Run one of the following on the same machine:

```sh
phtt hook config codex
phtt hook config claude-code
```

Merge the printed `hooks.Stop` entry into `$CODEX_HOME/hooks.json` (default `~/.codex/hooks.json`)
or `~/.claude/settings.json`. Keep any existing entries. For Codex, review and trust the hook in
`/hooks`. The generated Codex command uses the default shell on each platform. If you configured
a different hook shell, adapt the command for that shell before trusting it.

A completion hook only asks the running collector to check its existing history sooner.
It ignores the agent's input and sends nothing itself. Other agents and installs without hooks
continue to use file watching and periodic scans.

## What is collected

| Sent | Never sent |
|---|---|
| timestamp | prompts and responses |
| agent | tool calls and their output |
| provider, model | file paths and project names |
| input, output, cache read, cache write, reasoning tokens | secrets and environment variables |
| device id, event id | raw transcripts |

The collector only reads agent history files. It does not edit any agent's configuration. Counts
are self-reported by each collector, and the leaderboard says so.

## Architecture

```mermaid
flowchart LR
  subgraph machine[Your machine]
    H[Agent history files<br/>Codex, Claude Code, OMP, Pi] --> A[phtt-adapters<br/>parse token counts only]
    A --> C[phtt collector]
  end
  C -- device code pairing --> ID[Purdue Hackers ID]
  C -- id token once --> S
  C -- records, device token --> S[phtt-server<br/>axum + SQLite]
  ID -. JWKS .-> S
  S -- SSE and JSON --> D[Dashboard<br/>web/]
  D -- authorization code + PKCE --> ID
```

- `phtt-core` holds the shared types, the adapter trait and the wire bodies.
- `phtt-adapters` turns each agent's history into usage records and keeps nothing else.
- `phtt` is the collector CLI. Pairing uses the ID device grant, sends the ID token to the server once,
  and keeps only the device token the server returns.
- `phtt-server` verifies ID tokens, stores usage in SQLite, and serves the dashboard.
- `web/` is the static dashboard embedded in the server binary.

The HTTP contract is in [docs/api.md](docs/api.md). Hosting the server is covered in
[docs/deploy.md](docs/deploy.md).

## Development

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

Run the server locally with a development login that skips Purdue Hackers ID:

```sh
PHTT_DEV_LOGIN=1 cargo run -p phtt-server
```

It listens on port 8787 (`BIND` overrides the address). `PHTT_DEV_LOGIN` is for local work only and must not be set
on a public server.

To preview the dashboard without a server or a Purdue Hackers ID session, run
`node web/dev-server.mjs 18793` and open `http://127.0.0.1:18793/`. Use the demo banner
to switch between sample usage, signed out, no devices, and a paired device with no usage.

Check the installer against a fake local release (needs `python3`, `tar`, `xz`):

```sh
sh scripts/test-install.sh
```

Releases are built by `.github/workflows/release.yml` when a `v*` tag is pushed.

## Contributing

Issues and pull requests are welcome. Keep the privacy rule intact: nothing that could expose
prompts, responses, tool calls, paths or secrets may be read into a record or logged. Test fixtures
must be small synthetic files.

## License

MIT. See [LICENSE](LICENSE).

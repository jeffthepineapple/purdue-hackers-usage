#!/usr/bin/env bash
# Reads a GitHub token from the clipboard, tests it against GitHub, then stores it on the shared
# server as GITHUB_TOKEN and restarts the service. The token is never printed or put in argv.
set -euo pipefail

HOST=${PHTT_HOST:-phack.sh}
PORT=${PHTT_SSH_PORT:-10022}
FP='SHA256:/faA+S9/SW1o775zi8jGdeegtr6UDOmKSAqLS4HeyaM'

if command -v wl-paste >/dev/null; then token=$(wl-paste --no-newline)
elif command -v xclip >/dev/null; then token=$(xclip -selection clipboard -o)
elif command -v pbpaste >/dev/null; then token=$(pbpaste)
else echo "no clipboard tool (wl-paste, xclip or pbpaste)" >&2; exit 1; fi
token=$(printf %s "$token" | tr -d '[:space:]')
case $token in
  ghp_*|github_pat_*) ;;
  *) echo "clipboard does not hold a GitHub token (expected ghp_ or github_pat_)" >&2; exit 1 ;;
esac

code=$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" \
  -H 'Accept: application/vnd.github+json' https://api.github.com/users/octocat/events/public)
[ "$code" = 200 ] || { echo "GitHub rejected the token (HTTP $code). Nothing was saved." >&2; exit 1; }
scopes=$(curl -s -D - -o /dev/null -H "Authorization: Bearer $token" https://api.github.com/user |
  tr -d '\r' | awk -F': ' 'tolower($1)=="x-oauth-scopes"{print $2}')
[ -z "${scopes:-}" ] || echo "note: this token has scopes (${scopes}); none are needed" >&2
echo "GitHub accepts the token."

known=$(mktemp); trap 'rm -f "$known"' EXIT
ssh-keyscan -p "$PORT" -t ed25519 "$HOST" 2>/dev/null >"$known"
[ "$(ssh-keygen -lf "$known" | awk '{print $2}')" = "$FP" ] || { echo "server host key mismatch" >&2; exit 1; }
ssh_() { ssh -o UserKnownHostsFile="$known" -o StrictHostKeyChecking=yes -o BatchMode=yes -p "$PORT" "$USER@$HOST" "$@"; }

# The token travels on stdin only; the remote side writes it with mode 600.
printf 'GITHUB_TOKEN=%s\n' "$token" | ssh_ "sudo -n -u p-tokens sh -c '
  mkdir -p /proj/tokens/.config/phtt && chmod 700 /proj/tokens/.config/phtt &&
  umask 077 && cat > /proj/tokens/.config/phtt/server.env && chmod 600 /proj/tokens/.config/phtt/server.env &&
  XDG_RUNTIME_DIR=/run/user/30051 systemctl --user restart phtt-server.service'"
sleep 3
[ "$(curl -s -o /dev/null -w '%{http_code}' https://tokens.phack.sh/healthz)" = 200 ] \
  && echo "Saved. Server restarted and healthy." || { echo "Saved, but /healthz is not 200" >&2; exit 1; }

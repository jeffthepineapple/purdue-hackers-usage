#!/bin/sh
set -eu

root=/proj/tokens
repo="$root/auto-src"
state="$root/.deployed-commit"
export PATH="$root/.cargo/bin:$PATH"
export XDG_RUNTIME_DIR="/run/user/$(id -u)"

exec 9>"$root/.deploy.lock"
flock -n 9 || exit 0

if [ ! -d "$repo/.git" ]; then
  git clone --no-checkout https://github.com/jeffthepineapple/purdue-hackers-usage.git "$repo"
fi
git -C "$repo" fetch --quiet origin main
commit=$(git -C "$repo" rev-parse FETCH_HEAD)
if [ -f "$state" ] && [ "$(cat "$state")" = "$commit" ]; then
  exit 0
fi
git -C "$repo" checkout --quiet --detach "$commit"
if [ ! -e "$repo/target" ]; then
  ln -s "$root/src/target" "$repo/target"
fi
(cd "$repo" && sh deploy/phack.sh)
printf '%s\n' "$commit" > "$state.tmp"
mv "$state.tmp" "$state"
printf 'Deployed %s\n' "$commit"

#!/bin/sh
set -eu
umask 077
root=/proj/tokens
export PATH="$root/bin:$PATH"
work=$(mktemp -d "$root/data/.backup.XXXXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
exec 9>"$root/.backup.lock"
flock -n 9 || { echo 'Backup already running' >&2; exit 1; }
sqlite3 "$root/data/phtt.db" ".backup '$work/phtt.db'"
test "$(sqlite3 "$work/phtt.db" 'PRAGMA integrity_check;')" = ok
name="phtt-$(date -u +%Y%m%dT%H%M%SZ)-$(basename "$work").db.enc"
openssl enc -aes-256-cbc -salt -pbkdf2 -iter 600000 -in "$work/phtt.db" -out "$work/$name" -pass "file:$root/.config/phtt-backup/key"
rclone copyto --config "$root/.config/phtt-backup/rclone.conf" "$work/$name" "phtt-backup:phtt-backups/$name"
echo "Backup uploaded: $name"

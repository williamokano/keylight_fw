#!/bin/sh
# Container health = "can this container do its job?", which here means: can it
# write the log file. It deliberately does NOT probe the light — the light going
# offline is the very thing we are here to observe, so that must not mark the
# container unhealthy.
#
# Logic:
#   - No log dir mounted (file logging not in use) -> healthy; `docker logs`
#     still works, so the container is not pointless.
#   - A log dir is mounted but not writable by the user the tool runs as
#     (PUID:PGID, or the --user override) -> UNHEALTHY; the `tee` would fail and
#     the container is pointless.
#
# LOG_PATH defaults to /logs (where docker-compose.yml mounts the log volume).
LOG_PATH="${LOG_PATH:-/logs}"

[ -d "$LOG_PATH" ] || exit 0   # nothing mounted to write to -> healthy

# Create and remove a probe file, as the user that actually writes the log.
writetest='d=$1; t="$d/.healthcheck.$$"; (: > "$t") 2>/dev/null && rm -f "$t" 2>/dev/null'

if [ "$(id -u)" = "0" ]; then
    su-exec "${PUID:-1000}:${PGID:-1000}" sh -c "$writetest" _ "$LOG_PATH" || exit 1
else
    sh -c "$writetest" _ "$LOG_PATH" || exit 1
fi
exit 0

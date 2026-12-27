#!/bin/sh
# NAS-friendly user handling, the LinuxServer.io way.
#
# When the container starts as root (the default), it:
#   1. chowns the mounted data dirs to PUID:PGID so the unprivileged user can
#      write to them — even if the host folder was created as root (which is
#      what Docker/Portainer does for a brand-new bind mount);
#   2. drops to PUID:PGID (default 1000:1000) and runs the command.
#
# Dirs chowned: /logs and /data if present, plus any space-separated paths in
# $CHOWN_PATHS. Set a dir's ownership once per start — cheap for a log dir.
#
# If the container was instead started as a specific user (docker run --user /
# compose `user:`), we are not root and cannot chown or change user, so we just
# run the command as-is; the host dir must then already be writable by that user.
set -e

PUID="${PUID:-1000}"
PGID="${PGID:-1000}"

if [ "$(id -u)" = "0" ]; then
    for d in /logs /data $CHOWN_PATHS; do
        [ -d "$d" ] && chown -R "$PUID:$PGID" "$d" 2>/dev/null || true
    done
    exec su-exec "$PUID:$PGID" "$@"
fi

exec "$@"

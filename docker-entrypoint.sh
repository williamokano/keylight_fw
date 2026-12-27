#!/bin/sh
# NAS-friendly user handling, the LinuxServer.io way.
#
# When the container starts as root (the default), drop privileges to
# PUID:PGID (default 1000:1000) before running the command, so anything the
# tool writes to a mounted volume — a `backup`/`dump` output, or a log file you
# `tee` into — is owned by your NAS user instead of root or a random uid.
#
# If the container was instead started as a specific user (e.g. `docker run
# --user 1001:100`), we are not root and cannot change user, so just run the
# command as-is. That path works too.
set -e

if [ "$(id -u)" = "0" ]; then
    exec su-exec "${PUID:-1000}:${PGID:-1000}" "$@"
fi

exec "$@"

#!/bin/sh
# Installs what store-web depends on, one at a time, so parallel tests do not race on npm ci, skipping reinstall when
# node_modules is intact and the package-lock.json SHA-256 matches (crux#450).
cd "$(dirname "$0")" || exit
exec flock package-lock.json sh -c '
  [ -f node_modules/.package-lock.json ] &&
    sha256sum -c --status node_modules/.package-lock.sha256 2>/dev/null &&
    exit 0
  rm -f node_modules/.package-lock.sha256
  npm ci --no-audit --no-fund --loglevel=error >&2 &&
    sha256sum package-lock.json > node_modules/.package-lock.sha256.tmp &&
    mv node_modules/.package-lock.sha256.tmp node_modules/.package-lock.sha256'

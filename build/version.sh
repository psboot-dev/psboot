#!/bin/sh
# This checkout's "<release> <build id>": the workspace's version, which is the last release's, and HEAD's commit by its
# time, 202612140505g78a93b3, or nothing outside git.
# Usage: build/version.sh
set -eu
cd "$(dirname "$0")/.."
echo "$(sed -n '/^\[workspace.package\]/,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)" \
    "$(TZ=UTC git log -1 --abbrev=7 --date=format-local:%Y%m%d%H%M --format=%cdg%h 2>/dev/null)"

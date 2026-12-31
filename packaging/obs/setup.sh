#!/bin/bash
# The Open Build Service's projects that build psboot's packages: home:psboot the releases, from the branch obs, and
# home:psboot:pre the prereleases too, from obs-pre (.github/workflows/obs.yml makes both). Run again, it brings them up
# to this file. Needs osc, signed in.
# Usage: packaging/obs/setup.sh [project]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PROJECT="${1:-home:psboot}"

# <name> <arches, with commas> <the paths of what it builds with, the first one first>. Fedora's own repositories stay
# at the release's Rust, which is too old; the updates have the current one. EL's paths are written out, since the
# service's list of distributions has no EL 10.
repositories() {
    while read -r name arches paths; do
        # rebuild: only for new sources, not for each new compiler.
        echo "<repository name=\"$name\" rebuild=\"local\">"
        for p in $paths; do echo "<path project=\"${p%/*}\" repository=\"${p#*/}\"/>"; done
        for a in ${arches//,/ }; do echo "<arch>$a</arch>"; done
        echo "</repository>"
    done <<'E2'
Fedora_44 x86_64,aarch64 Fedora:44/update
Fedora_45 x86_64,aarch64 Fedora:45/update
Fedora_Rawhide x86_64,aarch64 Fedora:Rawhide/standard
EL_9 x86_64,aarch64 Fedora:EPEL:9/standard AlmaLinux:9/standard
EL_10 x86_64,aarch64 Fedora:EPEL:10/standard AlmaLinux:10/standard
Arch x86_64 Arch:Extra/standard
Debian_13 x86_64,aarch64 Debian:13/standard
xUbuntu_26.04 x86_64,aarch64 Ubuntu:26.04/universe
E2
}

project() { # <project> <branch> <title>
    local people
    # Who is in it stays.
    people="$(osc meta prj "$1" 2>/dev/null | grep -E '<(person|group) ' || true)"
    [ -n "$people" ] || people="<person userid=\"$(osc whois | cut -d: -f1)\" role=\"maintainer\"/>"
    osc meta prj "$1" -F - <<E2
<project name="$1">
  <title>$3</title>
  <description>https://github.com/psboot-dev/psboot, docs/install.md</description>
  $people
  $(repositories)
</project>
E2
    osc meta pkg "$1" psboot -F - <<E2
<package name="psboot" project="$1"><title>psboot</title><description/></package>
E2
    osc api -X PUT -T "$HERE/_constraints" "/source/$1/psboot/_constraints"
    osc api -X PUT -d "$(sed "s/@BRANCH@/$2/" "$HERE/_service")" "/source/$1/psboot/_service"
    echo "https://build.opensuse.org/project/show/$1"
}
project "$PROJECT" obs "psboot"
project "$PROJECT:pre" obs-pre "psboot: prereleases"

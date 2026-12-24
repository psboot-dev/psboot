#!/bin/bash
# Pushes ghcr.io/<owner>/PACKAGE:KEY, an OCI index of the artifacts :KEY-amd64 and :KEY-arm64, under each TAG too, and
# says its reference by digest (ref=) in $GITHUB_OUTPUT: .github/index.sh PACKAGE KEY [TAG...] with GITHUB_TOKEN. The
# same children make the same bytes, so every tag has the same digest; a tag that has it already is not pushed.
set -euo pipefail
repo="${GITHUB_REPOSITORY_OWNER,,}/$1" key="$2"
shift
cd "$(mktemp -d)"
# A child's descriptor, by the bytes the registry serves.
desc() {
  skopeo inspect --raw "docker://ghcr.io/$repo:$key-$1" > "$1.json"
  jq -cS --arg a "$1" --arg d "sha256:$(sha256sum < "$1.json" | cut -d' ' -f1)" --argjson s "$(stat -c %s "$1.json")" \
    '{mediaType: (.mediaType // "application/vnd.oci.image.manifest.v1+json"), digest: $d, size: $s,
      platform: {architecture: $a, os: "linux"}} + if .artifactType then {artifactType} else {} end' "$1.json"
}
a="$(desc amd64)"
b="$(desc arm64)"
jq -jcSn --argjson a "$a" --argjson b "$b" \
  '{schemaVersion: 2, mediaType: "application/vnd.oci.image.index.v1+json", manifests: [$a, $b]}' > index.json
cat index.json && echo
digest="sha256:$(sha256sum < index.json | cut -d' ' -f1)"
token=
for t in "$@"; do
  [ "$(skopeo inspect --raw "docker://ghcr.io/$repo:$t" 2>/dev/null | sha256sum)" != "$(sha256sum < index.json)" ] || continue
  [ -n "$token" ] || token="$(printf 'user = "%s:%s"\n' "$GITHUB_ACTOR" "$GITHUB_TOKEN" | curl -fsS -K - \
    "https://ghcr.io/token?service=ghcr.io&scope=repository:$repo:pull,push" | jq -r .token)"
  put="$(printf 'header = "Authorization: Bearer %s"\n' "$token" | curl -fsS -K - -X PUT -o /dev/null -D - \
    -H 'Content-Type: application/vnd.oci.image.index.v1+json' --data-binary @index.json \
    "https://ghcr.io/v2/$repo/manifests/$t" | tr -d '\r' | sed -n 's/^docker-content-digest: *//Ip')"
  [ "$put" = "$digest" ] || { echo "::error::ghcr.io/$repo:$t is ${put:-not pushed}, not $digest"; exit 1; }
  echo "ghcr.io/$repo:$t $digest"
done
echo "ref=ghcr.io/$repo@$digest" >> "$GITHUB_OUTPUT"

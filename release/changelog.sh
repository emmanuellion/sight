#!/usr/bin/env bash
# CHANGELOG.md from the tags: each version, newest first, its date and what its commits changed
# (each commit's subject, cut into points at " ; "). Run by the CI at each release.
# `release/changelog.sh v0.13.0` prints that version's part alone: the release's notes.
set -euo pipefail
cd "$(dirname "$0")/.."
tags=($(git tag --list 'v*' --sort=v:refname))

# section <index in tags>
section() {
  local tag=${tags[$1]} prev=""
  [ "$1" -gt 0 ] && prev=${tags[$(($1 - 1))]}
  echo "## $tag · $(git log -1 --format=%ad --date=short "$tag")"
  echo
  git log --no-merges --reverse --format=%s "${prev:+$prev..}$tag" \
    | { grep -v '^Changelog' || true; } \
    | awk '{ n = split($0, p, " ; "); for (i = 1; i <= n; i++) {
        gsub(/@[A-Za-z0-9_-]+/, "`&`", p[i]) # in code, so GitHub does not mention (and notify) a user
        print "- " p[i]
      } }'
}

if [ $# -eq 1 ]; then
  for i in "${!tags[@]}"; do
    [ "${tags[$i]}" = "$1" ] && section "$i"
  done
  exit 0
fi
{
  echo "# Nouveautés"
  echo
  echo "Chaque version de sight, de la plus récente à la plus ancienne. Ce fichier se met à jour"
  echo "tout seul à chaque nouvelle version (\`release/changelog.sh\`, lancé par la CI)."
  for ((i = ${#tags[@]} - 1; i >= 0; i--)); do
    echo
    section "$i"
  done
} > CHANGELOG.md

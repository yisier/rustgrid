#!/usr/bin/env bash
# Print the changelog section of a build published from `main`: the user-visible commits (`feat`,
# `fix` and `perf`) since the previous one, in the format `src/app/changelog.rs` reads.
#
#   tools/release/release-notes.sh <version> [<previous tag or commit>]
set -euo pipefail

version=$1
previous=${2:-}
# A change that reached two branches as separate commits is listed once.
subjects=$(git log --no-merges --reverse --format=%s "${previous:+$previous..}HEAD" | awk '!seen[$0]++')

# `feat(query): text` becomes `- query: text`.
group() {
  local lines
  lines=$(sed -nE "s/^($2)\(([^)]*)\)!?: (.*)/- \2: \3/p; s/^($2)!?: (.*)/- \2/p" <<<"$subjects")
  [ -z "$lines" ] || printf '\n### %s\n\n%s\n' "$1" "$lines"
}

echo "## [$version] - $(date -u +%F)"
notes=$(group Added feat; group Fixed 'fix|perf')
if [ -n "$notes" ]; then
  printf '%s\n' "$notes"
else
  printf '\nInternal changes only.\n'
fi

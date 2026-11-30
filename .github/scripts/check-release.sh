#!/usr/bin/env bash
# Check that a release tag, Cargo.toml, CHANGELOG.md and RELEASE_NOTES.md all
# describe the same release, so a tag cannot publish the wrong notes.
#
# Usage (from the repository root): .github/scripts/check-release.sh v0.9.0
set -euo pipefail

tag="${1:?usage: check-release.sh <tag, e.g. v0.9.0>}"
version="${tag#v}"
failed=0

fail() {
  echo "::error::$1"
  failed=1
}

if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  fail "tag '$tag' is not of the form vMAJOR.MINOR.PATCH"
fi

cargo_version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
if [[ "$cargo_version" != "$version" ]]; then
  fail "Cargo.toml version is '$cargo_version' but the tag is '$tag'"
fi

notes_title="$(head -n 1 RELEASE_NOTES.md | tr -d '\r')"
if [[ "$notes_title" != "# Release Notes — $tag" ]]; then
  fail "RELEASE_NOTES.md starts with '$notes_title'; expected '# Release Notes — $tag'"
fi

if ! grep -qF "## [$version]" CHANGELOG.md; then
  fail "CHANGELOG.md has no '## [$version]' section"
fi

if [[ "$failed" -eq 0 ]]; then
  echo "OK: $tag matches Cargo.toml, CHANGELOG.md and RELEASE_NOTES.md"
fi
exit "$failed"

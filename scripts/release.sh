#!/usr/bin/env bash
# Release Smriti: set the version, commit, tag and push. The tag starts
# .github/workflows/release.yml, which builds the installers and drafts the
# GitHub release. On Windows, run it in Git Bash.
#
#   scripts/release.sh 0.6.0
#   scripts/release.sh 0.6.0-rc.1     (marked as a pre-release)
#
# Shows the change and asks before anything is committed or pushed.
# See docs/RELEASE_CHECKLIST.md.
set -euo pipefail
cd "$(dirname "$0")/.."

die() { echo "$*" >&2; exit 1; }

version="${1:-}"
version="${version#v}"
tag="v$version"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.-]+)?$ ]] || die "Usage: $0 X.Y.Z[-rc.N]"

[ "$(git branch --show-current)" = master ] || die "Switch to master first."
[ -z "$(git status --porcelain)" ] || die "Commit or stash your changes first."
git fetch -q origin master --tags
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/master)" ] || die "master differs from origin/master: pull or push first."
! git rev-parse -q --verify "refs/tags/$tag" >/dev/null || die "$tag already exists."

# The first "version" in each is the app's own.
export version
files=(Cargo.toml Cargo.lock src-tauri/tauri.conf.json)
perl -0pi -e 's/^version = "[^"]*"/version = "$ENV{version}"/m' Cargo.toml
perl -0pi -e 's/"version": "[^"]*"/"version": "$ENV{version}"/' src-tauri/tauri.conf.json
cargo update -q -p smriti

git --no-pager diff -- "${files[@]}"
read -rp "Commit this, tag $tag and push both? [y/N] " answer
if [[ "$answer" != [Yy]* ]]; then
  git checkout -q -- "${files[@]}"
  die "Cancelled; nothing changed."
fi

# Already at this version: tag the commit as it is.
git diff --quiet -- "${files[@]}" || git commit -qm "chore(release): $tag" -- "${files[@]}"
git tag -a "$tag" -m "Smriti $tag"
git push --atomic origin master "$tag"
echo "Building: https://github.com/ChivukulaVirinchi/photovault/actions/workflows/release.yml"

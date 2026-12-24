#!/bin/sh
# Prüft version.sh in einem Wegwerf-Repo. Aufruf: sh tools/version_test.sh
set -eu
script=$(cd "$(dirname "$0")" && pwd)/version.sh
repo=$(mktemp -d)
trap 'rm -rf "$repo"' EXIT
cd "$repo"
git init -q
commit() { git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false commit -q --allow-empty -m "$1"; }
# Tag, erwartete Version, danach die Commits
check() {
  tag=$1 want=$2
  shift 2
  commit start
  git tag "$tag"
  for subject; do commit "$subject"; done
  got=$(sh "$script")
  [ "$got" = "$want" ] || { echo "$tag + $*: '$got' statt '$want'"; exit 1; }
}
check v0.4.4 '' 'docs: feat: nur erwähnt' 'chore(deps): kleine Updates' 'Version 0.5.0: ohne Art'
check v0.4.5 0.4.6 'ci: x' 'fix(deps): y'
check v0.4.9 0.4.10 'perf: x'
check v0.9.0 0.10.0 'fix: x' 'feat(ftp): y' 'docs: z'
check v0.10.0 0.11.0 'refactor!: x'
check v1.2.3 2.0.0 'feat: x' 'fix(conf)!: y'
echo "version.sh: in Ordnung"

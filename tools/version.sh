#!/bin/sh
# Nächste Version nach den Commits seit dem letzten Tag: "feat:" erhöht die mittlere Zahl, "fix:" und "perf:" die letzte,
# "!" vor dem Doppelpunkt die erste (vor 1.0 die mittlere). Keine Ausgabe: Es gibt nichts zu veröffentlichen.
set -eu
last=$(git describe --tags --abbrev=0 --match 'v[0-9]*')
git log --format=%s "$last..HEAD" | awk -v last="${last#v}" '
  /^[a-z]+(\([^)]*\))?!:/ { breaking = 1 }
  /^feat(\([^)]*\))?:/ { feature = 1 }
  /^(fix|perf)(\([^)]*\))?:/ { fix = 1 }
  END {
    split(last, v, ".")
    if (breaking && v[1] > 0) print v[1] + 1 ".0.0"
    else if (breaking || feature) print v[1] "." v[2] + 1 ".0"
    else if (fix) print v[1] "." v[2] "." v[3] + 1
  }'

#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Runs the shell test suite of the old guard (the earlier shell suite at ci/tests/secret-scan.test.sh, text
# unchanged) against either the old scripts or this program.
#
#   OLD_GUARD_PATH=<dir> old-suite.sh CLONE old
#   OLD_GUARD_PATH=<dir> old-suite.sh CLONE new CIDX_GUARD_BINARY
#
# The suite finds the hooks as <repo>/$OLD_GUARD_PATH/<name> and copies them (OLD_GUARD_PATH is the
# directory of the old guard inside the clone, given by the caller); in the
# `new` mode a scratch copy of that layout holds the policy data of the clone and, in place
# of the two hooks the suite runs, one-line shims that exec the program with the hook name.
set -euo pipefail
src=$(cd "$1" && pwd)
mode=$2
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
g="$src/${OLD_GUARD_PATH:?set OLD_GUARD_PATH to the directory of the old guard inside the clone}"
if [ "$mode" = new ]; then
  bin=$(readlink -f "$3")
  mkdir -p "$tmp/ci/tests" "$tmp/$OLD_GUARD_PATH"
  cp "$src/ci/tests/secret-scan.test.sh" "$tmp/ci/tests/"
  cp "$g"/patterns.sh "$g"/secret-scan-allow.list "$g"/moved-from.list "$g"/secret-scan.canary "$g"/forbidden-commits.list "$tmp/$OLD_GUARD_PATH/"
  for hook in secret-scan ai-attribution forbidden-commits credential-paths; do
    printf '#!/bin/sh\nexec "%s" %s "$@"\n' "$bin" "$hook" >"$tmp/$OLD_GUARD_PATH/$hook"
    chmod +x "$tmp/$OLD_GUARD_PATH/$hook"
  done
  bash "$tmp/ci/tests/secret-scan.test.sh"
else
  bash "$src/ci/tests/secret-scan.test.sh"
fi

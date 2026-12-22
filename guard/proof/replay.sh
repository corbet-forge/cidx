#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Replays real history through the old hooks (the shell scripts) and the new program and
# compares stdout, stderr, the exit status and the findings log of every push, byte for byte.
#
#   OLD_GUARD_PATH=<dir> replay.sh CLONE NEW_BINARY WORKDIR COMMITS REPO[=owner/name]...
#
#   CLONE holds the old guard (shell scripts) at OLD_GUARD_PATH, the directory of the guard inside it.
#
# For every repository (a full clone with origin/main) a bare scratch copy is made, all its
# refs are removed, and for each of the last COMMITS first-parent commits C with parent P the
# push "P -> C on refs/heads/main" is simulated: the ref main is set to P, the objects of C are
# present but unreferenced (as in pre-receive), and the hook is fed `P C refs/heads/main` from
# inside the bare repository. Four hooks, two modes for secret-scan (the shipped default and
# every class enforced). The output names rules and file:line, never a value: it may be kept.
set -uo pipefail
src=$(cd "$1" && pwd) new=$(readlink -f "$2") work=$3 n=$4
shift 4
mkdir -p "$work"
work=$(cd "$work" && pwd)
g="$src/${OLD_GUARD_PATH:?set OLD_GUARD_PATH to the directory of the old guard inside the clone}"
OLDG="$work/old-guard" NEWG="$work/new-guard"
rm -rf "$OLDG" "$NEWG"
mkdir -p "$OLDG" "$NEWG"
cp "$g"/* "$OLDG"/
chmod +x "$OLDG"/secret-scan "$OLDG"/ai-attribution "$OLDG"/forbidden-commits "$OLDG"/credential-paths   # sync.sh installs them 0755
cp "$g"/patterns.sh "$g"/secret-scan-allow.list "$g"/moved-from.list "$g"/secret-scan.canary "$g"/forbidden-commits.list "$NEWG"/
# the old forbidden-commits reads a fixed path on the server; the proof points its copy at the list
sed -i "s|^list=.*|list=$OLDG/forbidden-commits.list|" "$OLDG/forbidden-commits"
grep -q "list=$OLDG" "$OLDG/forbidden-commits" || { echo "cannot point the old forbidden-commits at its list"; exit 2; }

total_diff=0
# one push through both implementations; args: label repo-dir old new ref hook [env...]
compare_push() {
  local label=$1 repo=$2 old=$3 newsha=$4 ref=$5 hook=$6
  shift 6
  local e=("$@")
  : >"$OLDG/findings.log"; : >"$NEWG/findings.log"
  local input="$old $newsha $ref"
  (cd "$repo" && printf '%s\n' "$input" | env GUARD_DIR="$OLDG" "${e[@]}" "$OLDG/$hook") >"$work/o.out" 2>"$work/o.err"
  echo $? >"$work/o.rc"
  (cd "$repo" && printf '%s\n' "$input" | env GUARD_DIR="$NEWG" GUARD_FORBIDDEN_LIST="$NEWG/forbidden-commits.list" "${e[@]}" "$new" "$hook") >"$work/n.out" 2>"$work/n.err"
  echo $? >"$work/n.rc"
  sed 's/^ts=[^ ]* //' "$OLDG/findings.log" >"$work/o.log"; sed 's/^ts=[^ ]* //' "$NEWG/findings.log" >"$work/n.log"
  local d=0 f
  for f in out err rc log; do cmp -s "$work/o.$f" "$work/n.$f" || d=1; done
  if [ $d = 1 ]; then
    total_diff=$((total_diff + 1))
    echo "DIFFERENT $label $hook ${e[*]:-} push $old..$newsha"
    for f in out err rc log; do cmp -s "$work/o.$f" "$work/n.$f" || { echo "  --- $f (old)"; head -c 600 "$work/o.$f"; echo "  --- $f (new)"; head -c 600 "$work/n.$f"; }; done
  fi
  [ "$(cat "$work/o.rc")" = 0 ] || rejected=$((rejected + 1))
  [ -s "$work/o.err" ] && noisy=$((noisy + 1))
  return 0
}
export -f compare_push 2>/dev/null || true

for spec in "$@"; do
  repo=${spec%%=*}; name=${spec#*=}; [ "$name" = "$spec" ] && name=org/$(basename "$repo")
  bare="$work/repositories/$name.git"
  rm -rf "$bare"; mkdir -p "$(dirname "$bare")"
  git clone -q --bare --no-local "$repo" "$bare"
  git -C "$bare" for-each-ref --format='delete %(refname)' | git -C "$bare" update-ref --stdin
  git -C "$bare" config gc.auto 0
  mapfile -t commits < <(git -C "$repo" rev-list --first-parent -n "$n" origin/main)
  echo "== $name: ${#commits[@]} commits"
  for hook in secret-scan ai-attribution forbidden-commits credential-paths; do
    for mode in default enforce; do
      [ "$hook" != secret-scan ] && [ "$mode" = enforce ] && continue
      rejected=0 noisy=0 pushes=0
      envs=()
      [ "$mode" = enforce ] && envs=(SECRET_SCAN_MODE=enforce SECRET_SCAN_ENFORCE='strict token generic path yaml')
      for c in "${commits[@]}"; do
        p=$(git -C "$repo" rev-parse -q --verify "$c^1" 2>/dev/null) || continue
        git -C "$bare" update-ref refs/heads/main "$p"
        compare_push "$name" "$bare" "$p" "$c" refs/heads/main "$hook" "${envs[@]}"
        pushes=$((pushes + 1))
      done
      printf '   %-18s %-8s pushes=%-4s refused=%-4s with-output=%-4s\n' "$hook" "$mode" "$pushes" "$rejected" "$noisy"
    done
  done
done
echo "differences: $total_diff"
[ "$total_diff" = 0 ]

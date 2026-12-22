#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Byte-for-byte comparison of the reference leak-scan (the Python tool) and this one.
#
#   compare.sh OLD NEW PATTERNS WORKDIR REPO...
#
#   OLD       the reference program (an executable)
#   NEW       this crate's leak-scan binary
#   PATTERNS  the pattern file used for the real repositories (never printed)
#   WORKDIR   an empty scratch directory
#   REPO...   repositories (full clones with an origin/main) to scan
#
# For every case both programs run with the same arguments; stdout, stderr and the exit
# status must be equal. A case prints its name, the status, the line count and a short digest
# of stdout, never the output itself, so a run over a private pattern file leaks nothing.
# Exits 0 when every case is equal, 1 when one differs.
set -u
OLD=$1 NEW=$2 PATTERNS=$3 WORK=$4
shift 4
REPOS=("$@")
FIXTURE_PATTERNS=$(cd "$(dirname "$0")/.." && pwd)/tests/fixtures/leak/patterns.txt

fail=0
n=0
# case_run NAME PATTERNS ARGS...   everything must be equal
# case_rc  NAME PATTERNS ARGS...   exit status and stdout must be equal; the text of stderr
#                                  names an engine detail (a regular-expression error, an
#                                  operating-system error, an argument-parser usage) and may differ
# PATTERNS "-" passes no --patterns at all and clears $LEAK_PATTERNS_FILE.
run_case() {
  local mode=$1 name=$2 pat=$3
  shift 3
  n=$((n + 1))
  # ONLY=<regex> runs just the cases whose name matches (to repeat a few after a change)
  [ -z "${ONLY:-}" ] || [[ $name =~ $ONLY ]] || return 0
  local d="$WORK/case.$n" prog
  mkdir -p "$d"
  local patargs=(--patterns "$pat")
  [ "$pat" = "-" ] && patargs=()
  for prog in old new; do
    local bin=$OLD
    [ $prog = new ] && bin=$NEW
    env -u LEAK_PATTERNS_FILE "$bin" "${patargs[@]}" "$@" >"$d/$prog.out" 2>"$d/$prog.err"
    echo $? >"$d/$prog.rc"
  done
  local verdict=equal
  local parts=(out err rc)
  [ "$mode" = rc ] && parts=(out rc) && verdict="equal(rc,stdout)"
  for f in "${parts[@]}"; do
    cmp -s "$d/old.$f" "$d/new.$f" || verdict="DIFFERENT($f)"
  done
  case $verdict in DIFFERENT*) fail=1 ;; esac
  printf '%-52s %-18s rc=%s lines=%s sha=%s\n' "$name" "$verdict" "$(cat "$d/new.rc")" \
    "$(wc -l <"$d/new.out")" "$(sha256sum <"$d/new.out" | cut -c1-12)"
}
case_run() { run_case all "$@"; }
case_rc() { run_case rc "$@"; }

# (a) to (e): real repositories, real patterns
for repo in "${REPOS[@]}"; do
  base=$(basename "$repo")
  case_run "git $base" "$PATTERNS" --git "$repo" --rev origin/main
  case_run "git json $base" "$PATTERNS" --git "$repo" --rev origin/main --format json
  case_run "history $base" "$PATTERNS" --history "$repo" --rev origin/main
  case_run "history json $base" "$PATTERNS" --history "$repo" --rev origin/main --format json
done

# a repository with the invented fixture patterns (its own fixtures hold the dirty tree)
for repo in "${REPOS[@]}"; do
  base=$(basename "$repo")
  case_run "git fixture patterns $base" "$FIXTURE_PATTERNS" --git "$repo" --rev origin/main
  case_run "history fixture patterns $base" "$FIXTURE_PATTERNS" --history "$repo" --rev origin/main --format json
done

# (d) sweep over the same repositories (links, one directory that is no repository, one
# repository that lacks the revision)
sweep="$WORK/sweep"
mkdir -p "$sweep/not-a-repo"
for repo in "${REPOS[@]}"; do ln -sfn "$repo" "$sweep/$(basename "$repo")"; done
git init -q "$sweep/no-origin-main"
case_run "sweep" "$PATTERNS" --sweep "$sweep"
case_run "sweep history" "$PATTERNS" --sweep "$sweep" --history
case_run "sweep json" "$PATTERNS" --sweep "$sweep" --format json
case_run "sweep history json" "$PATTERNS" --sweep "$sweep" --history --format json
case_run "sweep rev HEAD" "$PATTERNS" --sweep "$sweep" --rev HEAD

# (f) a throwaway tree built from the fixtures, with the invented fixture patterns
tree="$WORK/tree"
mkdir -p "$tree/vendor" "$tree/docs" "$tree/sub/deep" "$tree/.git"
FIX=$(dirname "$FIXTURE_PATTERNS")
cp "$FIX/dirty/private.txt" "$tree/private.txt"
cp "$FIX/clean/neutral.txt" "$tree/neutral.txt"
cp "$FIX/allowed/walkthrough.md" "$tree/docs/walkthrough.md"
printf 'box-alpha in an ignored path\n' >"$tree/vendor/x.txt"
printf 'box-alpha in a hidden git file\n' >"$tree/.git/config"
printf '\0\1\2 box-alpha \0' >"$tree/blob.bin"
printf 'ok line\nbox-alpha \xff\xfe broken \xc3 bytes 203.0.113.9\n\xe2\x82 truncated Alice\n' >"$tree/bad-utf8.txt"
printf 'one\r\ntwo box-alpha\r\n\r\nthree' >"$tree/crlf.txt"
printf 'unicode \xc3\xa9 caf\xc3\xa9 box-alpha \xf0\x9f\x98\x80 emoji\n' >"$tree/unicode.txt"
python3 - "$tree" <<'PY'
import sys
t = sys.argv[1]
open(f"{t}/long.txt", "w").write("x" * 400 + " box-alpha " + "y" * 400 + "\n" + "box-alpha " + "z" * 300 + "\n" + "w" * 300 + " Alice\n")
open(f"{t}/sub/deep/\u00e9box-alpha.nix", "w").write("clean\n")
PY
ln -s /home/alice/secret "$tree/link"
ln -s missing-target "$tree/broken-link"
ln -s docs "$tree/dirlink"
printf 'Copyright 2026 Alice\nAlice decided\nCopyright Alice, box-alpha\n' >"$tree/LICENSE"
printf 'walkthrough.md host a sample host used in the walkthrough text\nold/*.md host removed long ago and never matched\nprivate.txt * the whole file is a fixture\nnever.txt serial a serial pattern may exist elsewhere\n' >"$tree/.leak-allow"
case_run "tree" "$FIXTURE_PATTERNS" "$tree"
case_run "tree json" "$FIXTURE_PATTERNS" "$tree" --format json
case_run "tree reveal" "$FIXTURE_PATTERNS" "$tree" --reveal
case_run "tree no-allow" "$FIXTURE_PATTERNS" "$tree" --no-allow
case_run "tree exclude" "$FIXTURE_PATTERNS" "$tree" --exclude docs --exclude 'sub/*' --exclude private.txt
printf 'docs/* host a glob that covers the documents\n' >"$WORK/other.allow"
case_run "tree allow file" "$FIXTURE_PATTERNS" "$tree" --allow "$WORK/other.allow"
case_rc "tree allow file missing" "$FIXTURE_PATTERNS" "$tree" --allow "$WORK/nope.allow"
printf 'docs/a.md host\n' >"$tree/.leak-allow"
case_run "tree allow without reason" "$FIXTURE_PATTERNS" "$tree"
printf 'docs/a.md host ok\n' >"$tree/.leak-allow"
case_run "tree allow reason too short" "$FIXTURE_PATTERNS" "$tree"
printf 'docs/a.md Host a reason that is long enough\n' >"$tree/.leak-allow"
case_run "tree allow bad kind" "$FIXTURE_PATTERNS" "$tree"
rm -f "$tree/.leak-allow"
case_run "fixture clean" "$FIXTURE_PATTERNS" "$FIX/clean"
case_run "fixture dirty" "$FIXTURE_PATTERNS" "$FIX/dirty"
case_run "fixture allowed" "$FIXTURE_PATTERNS" "$FIX/allowed"
case_run "fixture allowed no-allow" "$FIXTURE_PATTERNS" "$FIX/allowed" --no-allow
case_run "fixture dirty abbreviated option" "$FIXTURE_PATTERNS" "$FIX/dirty" --rev HEAD --form json

# a revision of a throwaway repository: a rename, a deleted file, a submodule-less tree
g="$WORK/gitrepo"
git init -q -b main "$g"
git -C "$g" config user.email t@example.org
git -C "$g" config user.name Test
git -C "$g" config commit.gpgsign false
printf 'a\nb\n' >"$g/one.txt"
git -C "$g" add -A && git -C "$g" commit -q -m 'start'
printf 'a\nb\nbox-alpha 203.0.113.5\n' >"$g/one.txt"
git -C "$g" mv one.txt box-beta-moved.txt 2>/dev/null || git -C "$g" mv one.txt moved.txt
git -C "$g" add -A && git -C "$g" commit -q -m 'move, add a host named box-alpha'
printf 'x\n' >"$g/gone.txt"
git -C "$g" add -A && git -C "$g" commit -q -m 'add'
git -C "$g" rm -q gone.txt && git -C "$g" commit -q -m 'remove again'
git -C "$g" update-ref refs/remotes/origin/main HEAD
for rev in HEAD HEAD~2 origin/main nonexistent; do
  case_run "synthetic git rev $rev" "$FIXTURE_PATTERNS" --git "$g" --rev "$rev"
  case_run "synthetic history rev $rev" "$FIXTURE_PATTERNS" --history "$g" --rev "$rev" --format json
done
case_run "history via --git" "$FIXTURE_PATTERNS" --git "$g" --history
case_run "history needs a repository" "$FIXTURE_PATTERNS" --history
case_run "sweep with another target" "$FIXTURE_PATTERNS" --sweep "$WORK" "$tree"
case_run "no target" "$FIXTURE_PATTERNS"
case_run "two targets" "$FIXTURE_PATTERNS" "$tree" --git "$g"

# (4) the pattern file itself
: >"$WORK/empty.txt"
printf '# nothing\n' >"$WORK/comments.txt"
for text in 'host x*' 'Host abc' 'host' '@what x' '@ignore-path' '@allow-line host' '@allow-line Host x' 'host a.*' $'host abc\r'; do
  printf '%s\n' "$text" >"$WORK/bad.txt"
  case_run "pattern line: $text" "$WORK/bad.txt" "$tree"
done
printf 'host (unclosed\n' >"$WORK/bad.txt"
case_rc "pattern line: unclosed group" "$WORK/bad.txt" "$tree"
case_run "empty pattern file" "$WORK/empty.txt" "$tree"
case_run "comment-only pattern file" "$WORK/comments.txt" "$tree"
case_rc "unreadable pattern file" "$WORK/nope.txt" "$tree"
case_run "no pattern file given" - "$tree"

echo "cases: $n, status: $([ $fail = 0 ] && echo all-equal || echo DIFFERENCES)"
exit $fail

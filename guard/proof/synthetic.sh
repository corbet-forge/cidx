#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Synthetic pushes through the old hooks and the new program, compared byte for byte (stdout,
# stderr, exit status, findings log). Every secret-like and attribution-like text is assembled
# at run time from halves, so this file carries no literal of either shape.
#
#   OLD_GUARD_PATH=<dir> synthetic.sh CLONE NEW_BINARY WORKDIR
set -uo pipefail
src=$(cd "$1" && pwd) new=$(readlink -f "$2") work=$3
mkdir -p "$work"; work=$(cd "$work" && pwd)
g="$src/${OLD_GUARD_PATH:?set OLD_GUARD_PATH to the directory of the old guard inside the clone}"
OLDG="$work/old-guard" NEWG="$work/new-guard"
rm -rf "$OLDG" "$NEWG" "$work/repositories" "$work/w"; mkdir -p "$OLDG" "$NEWG"
cp "$g"/* "$OLDG"/
chmod +x "$OLDG"/secret-scan "$OLDG"/ai-attribution "$OLDG"/forbidden-commits "$OLDG"/credential-paths
cp "$g"/patterns.sh "$g"/secret-scan-allow.list "$g"/moved-from.list "$NEWG"/
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_0=gc.auto GIT_CONFIG_VALUE_0=0 GIT_CONFIG_KEY_1=maintenance.auto GIT_CONFIG_VALUE_1=false
R="$work/repositories/org/syn.git"; W="$work/w"
mkdir -p "$(dirname "$R")"; git init -q --bare "$R"; git init -q -b main "$W"
WG=(git -C "$W"); RG=(git --git-dir="$R")
cmp_count=0 diff_count=0 refused=0
base_commit() { printf 'base\n' >"$W/README"; "${WG[@]}" add -A; "${WG[@]}" commit -q -m base; "${WG[@]}" rev-parse HEAD; }

compare() { # label hook input-lines [env...]; runs in $R
  local label=$1 hook=$2 input=$3; shift 3
  local e=("$@") f d=0
  : >"$OLDG/findings.log"; : >"$NEWG/findings.log"
  (cd "$R" && printf '%s\n' "$input" | env GUARD_DIR="$OLDG" "${e[@]}" "$OLDG/$hook") >"$work/o.out" 2>"$work/o.err"; echo $? >"$work/o.rc"
  (cd "$R" && printf '%s\n' "$input" | env GUARD_DIR="$NEWG" GUARD_FORBIDDEN_LIST="$NEWG/forbidden-commits.list" "${e[@]}" "$new" "$hook") >"$work/n.out" 2>"$work/n.err"; echo $? >"$work/n.rc"
  sed -i "s|$OLDG|@G|g" "$work/o.out" "$work/o.err"; sed -i "s|$NEWG|@G|g" "$work/n.out" "$work/n.err"
  sed 's/^ts=[^ ]* //' "$OLDG/findings.log" >"$work/o.log"; sed 's/^ts=[^ ]* //' "$NEWG/findings.log" >"$work/n.log"
  for f in out err rc log; do cmp -s "$work/o.$f" "$work/n.$f" || d=1; done
  cmp_count=$((cmp_count + 1))
  [ "$(cat "$work/o.rc")" = 0 ] || refused=$((refused + 1))
  if [ $d = 1 ]; then
    diff_count=$((diff_count + 1)); echo "DIFFERENT: $label ($hook)"
    for f in out err rc log; do cmp -s "$work/o.$f" "$work/n.$f" || { echo "  --- $f old"; head -c 500 "$work/o.$f"; echo "  --- $f new"; head -c 500 "$work/n.$f"; }; done
  fi
  printf '%-62s %-17s old rc=%s new rc=%s\n' "$label" "$hook" "$(cat "$work/o.rc")" "$(cat "$work/n.rc")"
}
# put the objects of a commit into the bare repository without a ref (as in pre-receive)
objects() { "${WG[@]}" push -q "$R" "$1:refs/scratch/x" 2>/dev/null; "${RG[@]}" update-ref -d refs/scratch/x; }
setref() { "${RG[@]}" update-ref "$1" "$2"; }
delrefs() { "${RG[@]}" for-each-ref --format='delete %(refname)' | "${RG[@]}" update-ref --stdin; }
commit_on() { # base-sha message [author-email] [committer-email] -> sha ; FILES = lines "path=content" (content with printf %b escapes)
  local b=$1 msg=$2 ae=${3:-t@example.invalid} ce=${4:-t@example.invalid} kv p
  "${WG[@]}" reset -q --hard "$b"; "${WG[@]}" clean -qfd
  local IFS=$'\n'
  for kv in ${FILES:-}; do p=${kv%%=*}; mkdir -p "$W/$(dirname "$p")"; printf '%b\n' "${kv#*=}" >"$W/$p"; done
  IFS=$' \t\n'
  "${WG[@]}" add -A
  GIT_AUTHOR_EMAIL=$ae GIT_COMMITTER_EMAIL=$ce "${WG[@]}" commit -q --allow-empty -m "$msg"; "${WG[@]}" rev-parse HEAD
}
B=$(base_commit); objects "$B"
anth="anthro""pic"
cl="Cl""aude"; clow="cl""aude"

# ---- ai-attribution -------------------------------------------------------------------------------------------------------------------------------
delrefs; setref refs/heads/main "$B"
tools=(clau""de anthro""pic cod""ex open""ai g""pt copi""lot gem""ini cur""sor ai""der open""code)
for t in "${tools[@]}"; do
  s=$(commit_on "$B" "$(printf 'work\n\nCo-Authored-By: %s <x@example.invalid>' "$t")"); objects "$s"
  compare "trailer $t on main" ai-attribution "$B $s refs/heads/main"
done
s=$(commit_on "$B" "$(printf 'work\n\nco-authored-by: %s <x@y.z>' "$cl")"); objects "$s"; compare "lower-case trailer" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "$(printf 'work\n\n  %s-Session: abc' "$cl")"); objects "$s"; compare "session line, indented" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "$(printf 'work\n\nGenerated with [%s Code](https://x.invalid)' "$cl")"); objects "$s"; compare "generated-with line" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "$(printf 'work\n\nGENERATED WITH %s' "${cl^^}")"); objects "$s"; compare "generated-with, upper case" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "work" "bot@no""reply@$anth.com"); objects "$s"; compare "author address" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "work" "t@example.invalid" "no""reply@$anth.com"); objects "$s"; compare "committer address" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "$(printf 'work\n\n  \xf0\x9f\xa4\x96 robot line')"); objects "$s"; compare "robot line" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "$(printf 'work \xf0\x9f\xa4\x96 inside')"); objects "$s"; compare "robot inside a line (no match)" ai-attribution "$B $s refs/heads/main"
s=$(commit_on "$B" "a clean change"); objects "$s"; compare "clean" ai-attribution "$B $s refs/heads/main"
ai=$(commit_on "$B" "$(printf 'on an ai branch\n\nCo-Authored-By: %s <x@y.z>' "$cl")"); objects "$ai"
compare "AI trailer on branch claude/x (exempt)" ai-attribution "0000000000000000000000000000000000000000 $ai refs/heads/clau""de/x"
compare "AI trailer on branch copilot-fix (exempt)" ai-attribution "0000000000000000000000000000000000000000 $ai refs/heads/copi""lot-fix"
compare "AI trailer on branch claudex/y (NOT exempt)" ai-attribution "0000000000000000000000000000000000000000 $ai refs/heads/clau""dex/y"
compare "AI trailer on a tag" ai-attribution "0000000000000000000000000000000000000000 $ai refs/tags/v1"
compare "AI trailer on a notes ref (skipped)" ai-attribution "0000000000000000000000000000000000000000 $ai refs/notes/x"
setref refs/heads/clau""de/x "$ai"
m=$("${WG[@]}" reset -q --hard "$B"; "${WG[@]}" merge -q --no-ff -m "merge the ai branch" "$ai" >/dev/null 2>&1; "${WG[@]}" rev-parse HEAD); objects "$m"
compare "merge of an AI branch into main" ai-attribution "$B $m refs/heads/main"
compare "ref deletion" ai-attribution "$B 0000000000000000000000000000000000000000 refs/heads/main"
compare "two refs in one push" ai-attribution "$(printf '%s\n%s' "0000000000000000000000000000000000000000 $ai refs/heads/clau""de/x" "$B $s refs/heads/main")"
# a push to an empty repository (no non-AI ref at all)
delrefs
compare "first push, AI trailer, no refs yet" ai-attribution "0000000000000000000000000000000000000000 $ai refs/heads/main"
many=$B; for i in $(seq 1 6); do many=$(commit_on "$many" "step $i"); done; objects "$many"
setref refs/heads/main "$B"; compare "six clean commits" ai-attribution "$B $many refs/heads/main"

# ---- credential-paths -----------------------------------------------------------------------------------------------------------------------------
delrefs; setref refs/heads/main "$B"
for path in ".ci-credentials/x" "a/b/.ci-plan-credentials/y" ".candidate-render-credentials/z/w" "src/.credentials/k" "src/.credentials-file" "dir/.ci-credentials" "ok/credentials/x" "ok/.hidden/x" "a b/.ci-credentials/sp ace" ".ci-credentials/ü-é.txt"; do
  s=$(FILES="$path=data" commit_on "$B" "add"); objects "$s"; compare "adds $path" credential-paths "$B $s refs/heads/main"
done
s=$(FILES=".ci-credentials/a=1" commit_on "$B" "creds"); r=$(FILES="x=1" commit_on "$s" "later"); objects "$r"; compare "two commits, credentials in the first" credential-paths "$B $r refs/heads/main"
setref refs/heads/main "$s"; s2=$("${WG[@]}" reset -q --hard "$s"; "${WG[@]}" rm -q -r .ci-credentials; "${WG[@]}" commit -q -m "remove"; "${WG[@]}" rev-parse HEAD); objects "$s2"; compare "removes a credentials file (passes)" credential-paths "$s $s2 refs/heads/main"
s3=$("${WG[@]}" reset -q --hard "$s"; mkdir -p "$W/new"; "${WG[@]}" mv .ci-credentials/a new/a.txt; "${WG[@]}" commit -q -m "rename out"; "${WG[@]}" rev-parse HEAD); objects "$s3"; compare "renames a credentials file away" credential-paths "$s $s3 refs/heads/main"
setref refs/heads/main "$B"
side=$(FILES=".ci-credentials/s=1" commit_on "$B" "side"); main2=$(FILES="m=1" commit_on "$B" "main2")
mg=$("${WG[@]}" reset -q --hard "$main2"; "${WG[@]}" merge -q --no-ff -m "merge side" "$side" >/dev/null 2>&1; "${WG[@]}" rev-parse HEAD); objects "$mg"; objects "$main2"
setref refs/heads/main "$main2"; compare "merge that brings credentials in from the side parent" credential-paths "$main2 $mg refs/heads/main"
compare "ref deletion" credential-paths "$main2 0000000000000000000000000000000000000000 refs/heads/main"
compare "unreadable new object" credential-paths "$main2 1111111111111111111111111111111111111111 refs/heads/main"

# ---- forbidden-commits ----------------------------------------------------------------------------------------------------------------------------
delrefs; setref refs/heads/main "$B"
f1=$(FILES="f=1" commit_on "$B" "forbidden one"); f2=$(FILES="g=1" commit_on "$f1" "child of forbidden"); clean=$(FILES="h=1" commit_on "$B" "unrelated")
objects "$f1"; objects "$f2"; objects "$clean"
gone=2222222222222222222222222222222222222222
printf '# list\norg/syn %s\norg/syn %s\norg/other %s\norg/SYN-not %s\n' "$f1" "$gone" "$clean" "$clean" >"$OLDG/forbidden-commits.list"
sed -i "s|^list=.*|list=$OLDG/forbidden-commits.list|" "$OLDG/forbidden-commits"; cp "$OLDG/forbidden-commits.list" "$NEWG/forbidden-commits.list"
compare "tip descends from a forbidden commit" forbidden-commits "$B $f2 refs/heads/main"
compare "tip is the forbidden commit" forbidden-commits "$B $f1 refs/heads/main"
compare "unrelated tip" forbidden-commits "$B $clean refs/heads/main"
compare "ref deletion" forbidden-commits "$B 0000000000000000000000000000000000000000 refs/heads/main"
compare "unreadable new object" forbidden-commits "$B 3333333333333333333333333333333333333333 refs/heads/main"
compare "two refs, one bad" forbidden-commits "$(printf '%s\n%s' "$B $clean refs/heads/a" "$B $f2 refs/heads/b")"
printf '# only another repository\norg/other %s\n' "$f1" >"$OLDG/forbidden-commits.list"; cp "$OLDG/forbidden-commits.list" "$NEWG/forbidden-commits.list"
compare "the list names another repository only" forbidden-commits "$B $f2 refs/heads/main"
rm -f "$OLDG/forbidden-commits.list" "$NEWG/forbidden-commits.list"
compare "no list at all" forbidden-commits "$B $f2 refs/heads/main"

# ---- secret-scan: shapes the shell suite does not cover -----------------------------------------------------------------------------------------
delrefs; setref refs/heads/main "$B"
aws="AKIA""IOSFODNN7EXAMPLE"; gen="pass""word: Zq8xK2mPv9LrT4wYh7Nc"; gh="ghp""_$(printf 'a%.0s' $(seq 1 36))"
pk="-----BEGIN OPENSSH ""PRIVATE KEY-----"
modes=("" "SECRET_SCAN_MODE=enforce" "SECRET_SCAN_MODE=warn" "SECRET_SCAN_ENFORCE=generic")
longline="pass""word: Zq8xK2mPv9LrT4wYh7Nc$(printf 'x%.0s' $(seq 1 520))"
i=0
while IFS= read -r case_; do
  i=$((i + 1)); label=${case_%%|*}; spec=${case_#*|}
  FILES="$spec"; s=$(commit_on "$B" "case $i"); objects "$s"
  for m in "${modes[@]}"; do compare "$label [${m:-default}]" secret-scan "$B $s refs/heads/main" ${m:+$m} GITEA_REPO_USER_NAME=Org GITEA_REPO_NAME=Syn.Repo; done
done <<CASES
token in a file with spaces in its name|a b/c d.txt=x = $aws
generic with quotes|app/q.txt=pw = "$gen"
generic in yaml|app/q.yml=$gen
dotenv in a sub directory|a/b/.env.production=A=1
a key pair|keys/id_rsa=$pk
p12 file|keys/store.p12=x
kdbx file|vault.kdbx=x
secrets yaml, plain|deploy/secrets.yaml=data: abc
secrets yaml in a secrets directory|deploy/secrets/app.yaml=data: abc
secrets yaml with a sealed kind|deploy/secrets.yaml=kind: SealedSecret
secrets yaml, plain kind Secret|deploy/secrets.yaml=kind: Secret
two findings in one line|app/two.txt=a $aws b $gh
github token and aws on separate lines|app/three.txt=$gh\n$aws
a hunk with several added lines|app/many.txt=one\ntwo\n$aws\nfour\n$gen
fixture directory and a token|x/fixtures/y.txt=$aws
fixture directory and a generic|x/testdata/y.txt=$gen
CRLF line ending|app/crlf.txt=x = $aws\r
a long line over 500 characters|app/long.txt=$longline
a kebab resource name|k/s.yaml=secretName: my-app-tls-cert
a dotted expression|src/m.rs=secret = settings.editor_signing_secret_9.clone()
a line starting with plus signs|app/pp.txt=++ b/pkg/fixtures/x.txt\n$gen
non-ASCII file name|app/ü é.txt=x = $aws
an empty file|app/empty.txt=
CASES
# no GITEA names: the repository name comes from the path of the hook
s=$(FILES="app/t.txt=x = $aws" commit_on "$B" "path name"); objects "$s"
compare "repository name from the working directory" secret-scan "$B $s refs/heads/main"
compare "wiki push" secret-scan "$B $s refs/heads/main" GITEA_REPO_IS_WIKI=true
compare "ref deletion and a push in one" secret-scan "$(printf '%s\n%s' "$B 0000000000000000000000000000000000000000 refs/heads/x" "$B $s refs/heads/main")"
compare "a declared nothing: an empty line" secret-scan ""
compare "unreadable new object" secret-scan "$B 4444444444444444444444444444444444444444 refs/heads/main"
# a commit already on a ref is not new
setref refs/heads/other "$s"; compare "commit already on another ref (nothing new)" secret-scan "$B $s refs/heads/main"

echo "compared: $cmp_count, old refused: $refused, differences: $diff_count"
[ "$diff_count" = 0 ]

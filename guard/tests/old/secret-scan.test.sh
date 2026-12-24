#!/usr/bin/env bash
# Tests the forge push guards (the guard directory): secret-scan with seeded FAKE secrets (assembled at run time from halves, so this file carries no
# literal secret shape), the fault path (scanner missing or crashing must REJECT, in warn mode too) and the ai-attribution hook that now sources patterns.sh.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
guard=$(cd "$here/../../guard" && pwd)
command -v git >/dev/null && command -v awk >/dev/null || { echo "skip  git or awk is missing"; exit 0; }
# The cleanup tries twice: a git process that still writes into bare.git made the first rm fail once (a CI run, every test
# had passed), and with set -e a failing EXIT trap fails the suite. Automatic gc and maintenance, the likely writers, are off.
tmp=$(mktemp -d); trap 'rm -rf -- "$tmp" 2>/dev/null || rm -rf -- "$tmp"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_0=gc.auto GIT_CONFIG_VALUE_0=0 GIT_CONFIG_KEY_1=maintenance.auto GIT_CONFIG_VALUE_1=false
fails=0
check() { if "$@"; then echo "ok    $DESC"; else echo "FAIL  $DESC"; fails=$((fails + 1)); fi; }

# the guard directory under test (a copy, so a case can break it)
newguard() { rm -rf "$tmp/g"; mkdir "$tmp/g"; cp "$guard"/{patterns.sh,secret-scan,ai-attribution,secret-scan-allow.list,moved-from.list} "$tmp/g/"; }
git init -q --bare "$tmp/bare.git"; git init -q "$tmp/work"
W=(git -C "$tmp/work"); B=(git --git-dir="$tmp/bare.git")
"${W[@]}" checkout -q -b main; echo base > "$tmp/work/README"; "${W[@]}" add -A; "${W[@]}" commit -q -m base
"${W[@]}" push -q "$tmp/bare.git" main:refs/heads/main
base=$("${W[@]}" rev-parse HEAD)

# commit $1 = message with the files given as path=content pairs; the objects reach the bare repository WITHOUT a ref (as in pre-receive); prints the sha
mk() {
  local msg=$1; shift; "${W[@]}" reset -q --hard "$base"; "${W[@]}" clean -qfd
  local kv p; for kv in "$@"; do p=${kv%%=*}; mkdir -p "$tmp/work/$(dirname "$p")"; printf '%s\n' "${kv#*=}" > "$tmp/work/$p"; done
  "${W[@]}" add -A; "${W[@]}" commit -q --allow-empty -m "$msg"
  local sha; sha=$("${W[@]}" rev-parse HEAD)
  "${W[@]}" push -q "$tmp/bare.git" "$sha:refs/scratch/x"; "${B[@]}" update-ref -d refs/scratch/x; echo "$sha"
}
# run a hook for sha $2 on branch main: sets rc and out
run() { local hook=$1 sha=$2; rc=0; out=$(cd "$tmp/bare.git" && echo "$base $sha refs/heads/main" | GUARD_DIR="$tmp/g" "${@:3}" "$tmp/g/$hook" 2>&1) || rc=$?; }
rejects() { run "$@"; [ "$rc" -ne 0 ]; }
accepts() { run "$@"; [ "$rc" -eq 0 ]; }
enforce=(env SECRET_SCAN_MODE=enforce); warn=(env SECRET_SCAN_MODE=warn)

# fakes, assembled from halves
pk="-----BEGIN OPENSSH ""PRIVATE KEY-----"
age="AGE-SECRET-KEY-1""$(printf 'Q%.0s' $(seq 1 58))"
agepq="AGE-SECRET-KEY-PQ-""1$(printf 'Q%.0s' $(seq 1 58))"
gh="ghp""_$(printf 'a%.0s' $(seq 1 36))"
aws="AKIA""IOSFODNN7EXAMPLE"
goog="AIza""$(printf 'b%.0s' $(seq 1 35))"
slack="xoxb""-1234567890-abcdefghij"
stripe="sk_li""ve_$(printf 'c%.0s' $(seq 1 24))"
gen="pass""word: Zq8xK2mPv9LrT4wYh7Nc"
newguard

for pair in "private-key:$pk" "age-key:$age" "age-key:$agepq" "github-token:$gh" "aws-key:$aws" "google-api-key:$goog" "slack-token:$slack" "stripe-key:$stripe" "generic-secret:$gen"; do
  id=${pair%%:*}; val=${pair#*:}
  s=$(mk "add $id" "app/conf.txt=x = $val")
  DESC="$id is rejected in enforce mode"; check rejects secret-scan "$s" "${enforce[@]}"
  DESC="$id message names the rule and file:line"; check grep -q "\[$id\] app/conf.txt:1" <<<"$out"
  DESC="$id message never prints the value"; check bash -c '! grep -qF -- "$1" <<<"$2"' _ "$val" "$out"
  DESC="$id is accepted in warn mode but reported"; run secret-scan "$s" "${warn[@]}"; check bash -c '[ "$1" -eq 0 ] && grep -q "WARN" <<<"$2"' _ "$rc" "$out"
done

# every other literal the cheap test before a rule knows (a rule whose regex stands there is only run on a line that holds one)
for pair in "github-token:github""_pat_$(printf 'a%.0s' $(seq 1 60))" "github-token:gh""s_$(printf 'a%.0s' $(seq 1 36))" "aws-key:AS""IAIOSFODNN7EXAMPLE" "stripe-key:rk_li""ve_$(printf 'c%.0s' $(seq 1 24))" \
  "slack-token:xox""p-1234567890-abcdefghij" "generic-secret:API""_KEY = Zq8xK2mPv9LrT4wYh7Nc" "generic-secret:api""key: Zq8xK2mPv9LrT4wYh7Nc" "generic-secret:Pass""wd=Zq8xK2mPv9LrT4wYh7Nc" "generic-secret:client_sec""ret: Zq8xK2mPv9LrT4wYh7Nc" "generic-secret:TOK""EN=Zq8xK2mPv9LrT4wYh7Nc"; do
  id=${pair%%:*}; val=${pair#*:}
  s=$(mk "add $id" "app/conf.txt=x = $val")
  run secret-scan "$s" "${enforce[@]}"; DESC="$id is found behind the cheap test (${val:0:6}...)"; check grep -q "\[$id\] app/conf.txt:1" <<<"$out"
done

s=$(mk clean "app/a.txt=hello world" "app/b.txt=password: \${DB_PASSWORD}")
DESC="clean content and placeholders pass in enforce mode"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk sops "secrets/prod.yml=db: ENC[AES256_GCM,data:abcdefghijklmnopqrstuvwxyz0123456789,tag:x]")
DESC="a sops file passes"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk plain "secrets/prod.yml=db: hunter2")
DESC="an unencrypted new secrets YAML is rejected"; check rejects secret-scan "$s" "${enforce[@]}"
s=$(mk envfile ".env=A=1")
DESC=".env is rejected by name"; check rejects secret-scan "$s" "${enforce[@]}"
s=$(mk envex ".env.example=A=1")
DESC=".env.example passes"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk keyfile "deploy/id_ed25519=nothing")
DESC="an id_ed25519 file is rejected by name"; check rejects secret-scan "$s" "${enforce[@]}"

DESC="the marker on the line waives it"; s=$(mk marker "app/c.txt=x = $aws # push-guard: allow fake"); check accepts secret-scan "$s" "${enforce[@]}"
DESC="the marker on the line above waives it"; s=$(mk marker2 "app/c.txt=$(printf '# push-guard: allow fake\nx = %s' "$aws")"); check accepts secret-scan "$s" "${enforce[@]}"
DESC="the marker also waives class strict"; s=$(mk marker3 "app/c.txt=$pk # push-guard: allow fake"); check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk fixture "pkg/testdata/x.txt=$gen")
DESC="class generic is skipped under testdata/"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk fixture2 "pkg/testdata/x.txt=$pk")
DESC="class strict is NOT skipped under testdata/"; check rejects secret-scan "$s" "${enforce[@]}"
# per-repo allowlist read from the pushed tip
s=$(mk al "app/d.txt=x = $aws" ".push-guard-allow=app/*.txt aws-key")
DESC=".push-guard-allow waives a token rule for a path"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk al2 "app/d.txt=x = $age" ".push-guard-allow=app/*.txt")
DESC=".push-guard-allow never waives class strict"; check rejects secret-scan "$s" "${enforce[@]}"
# false-positive tuning from the corpus run (rollout notes in the design doc)
s=$(mk fp1 "styles/globex_styleguide.xlsx=x" "certs/ca.pem=-----BEGIN CERTIFICATE-----" "app/secret-generator.yaml=kind: ksops" "argo/secrets-apps.yaml=kind: Application" "k/c.yaml=serverCASecret: pg-k8s-web-server-tls" "src/m.rs=editor_signing_secret: settings.editor_signing_secret.clone()" "src/r.ts=signingSecret: c.env.K9_SIGNING_SECRET,")
DESC="no false positive on a styleguide name, a .pem certificate, ksops/Application manifests, a kebab-case secret name, a code expression"; check accepts secret-scan "$s" "${enforce[@]}"
sealed="Ag""B$(printf 'q1%.0s' $(seq 1 120))"
s=$(mk fp2 "k/Sealed.yaml=$(printf 'kind: SealedSecret\nspec:\n  encryptedData:\n    MARIADB_ROOT_PASSWORD: %s' "$sealed")")
DESC="SealedSecret ciphertext passes"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk fp3 "secrets.yml=$(printf 'kind: Secret\nstringData:\n  x: y')")
DESC="a plain kind: Secret named secrets*.yml is still flagged"; check rejects secret-scan "$s" "${enforce[@]}"
# only added lines count: a secret that stays untouched in an old line is not a finding
s=$(mk ctx "README=base")
DESC="a commit that adds nothing risky passes"; check accepts secret-scan "$s" "${enforce[@]}"
# declared commit
s=$(mk bypass "app/e.txt=x = $aws"); cp "$guard/secret-scan-allow.list" "$tmp/g/secret-scan-allow.list"; echo "$s" >> "$tmp/g/secret-scan-allow.list"
DESC="a commit declared in secret-scan-allow.list is skipped"; check accepts secret-scan "$s" "${enforce[@]}"
newguard
# deletion of a ref
DESC="a ref deletion passes"; rc=0; (cd "$tmp/bare.git" && echo "$base 0000000000000000000000000000000000000000 refs/heads/x" | GUARD_DIR="$tmp/g" SECRET_SCAN_MODE=enforce "$tmp/g/secret-scan") >/dev/null 2>&1 || rc=$?; check test "$rc" -eq 0

# an added line that starts with `++ ` shows in the diff as `+++ `: it is content, never a file header (it used to give the lines after it a fake path)
s=$(mk hdr1 "app/h.txt=$(printf '++ b/pkg/fixtures/x.txt\n%s' "$gen")")
DESC="a content line that looks like a file header does not move the next lines into a fixtures/ path"; check rejects secret-scan "$s" "${enforce[@]}"
DESC="... and the finding names the real file"; check grep -q "\[generic-secret\] app/h.txt:2" <<<"$out"
s=$(mk hdr2 "app/h2.txt=$(printf '++ b/ok/x.md\nx = %s' "$aws")" ".push-guard-allow=ok/*.md aws-key")
DESC="a content line that looks like a file header does not make .push-guard-allow match a fake path"; check rejects secret-scan "$s" "${enforce[@]}"
s=$(mk hdr3 "app/h3.txt=$(printf '++ plain text\nhello')")
DESC="a content line that starts with '++ ' alone is no finding"; check accepts secret-scan "$s" "${enforce[@]}"
s=$(mk hdr4 "a/one.txt=hello" "pkg/fixtures/two.txt=$gen")
DESC="real file headers still apply: generic stays off under fixtures/ in a multi-file commit"; check accepts secret-scan "$s" "${enforce[@]}"

# ---- moved history: a blob in the history of the PINNED commit of the DECLARED source is not scanned again; everything else is ---------------------------------
# The old repository (src) and a throwaway repository (other) get their history by a plain push (no guard there, as the old commits predate it); the new
# repository (dest) receives the same objects without a ref, as in pre-receive. moved-from.list has the lines `dest src commit`; GUARD_REPO_ROOT is the
# repositories directory.
newguard
repos="$tmp/repos"; mkdir -p "$repos/org"
for r in src other dest; do git init -q --bare "$repos/org/$r.git"; done
M=(git -C "$tmp/mwork"); git init -q "$tmp/mwork"; "${M[@]}" checkout -q -b main
printf 'fixture = %s\n' "$age" > "$tmp/mwork/fixture.txt"; printf 'x\n' > "$tmp/mwork/plain.txt"; "${M[@]}" add -A; "${M[@]}" commit -q -m "old first commit with a fixture"
old=$("${M[@]}" rev-parse HEAD)
"${M[@]}" push -q "$repos/org/src.git" main:refs/heads/main; "${M[@]}" push -q "$repos/org/other.git" main:refs/heads/main
# the objects of a commit reach dest without a ref
tomove() { "${M[@]}" push -q "$repos/org/dest.git" "$1:refs/scratch/x"; git --git-dir="$repos/org/dest.git" update-ref -d refs/scratch/x; }
# run secret-scan inside dest for sha $1 (rest: extra env)
rund() { local sha=$1; rc=0; out=$(cd "$repos/org/dest.git" && echo "0000000000000000000000000000000000000000 $sha refs/heads/main" | env GUARD_DIR="$tmp/g" GUARD_REPO_ROOT="$repos" GITEA_REPO_USER_NAME=org GITEA_REPO_NAME=dest SECRET_SCAN_MODE=enforce "${@:2}" "$tmp/g/secret-scan" 2>&1) || rc=$?; }
declare_src() { printf '# header\n%s\n' "$*" > "$tmp/g/moved-from.list"; }
mq() { # a new commit on top of $old with the given path=content pairs; prints the sha
  local msg=$1; shift; "${M[@]}" reset -q --hard "$old"; local kv p; for kv in "$@"; do p=${kv%%=*}; mkdir -p "$tmp/mwork/$(dirname "$p")"; printf '%s\n' "${kv#*=}" > "$tmp/mwork/$p"; done
  "${M[@]}" add -A; "${M[@]}" commit -q -m "$msg"; "${M[@]}" rev-parse HEAD; }
tomove "$old"
DESC="moved: the old commit with a fixture key is refused when no source is declared"; rund "$old"; check test "$rc" -ne 0
DESC="moved: ... the same without any moved-from.list"; rm -f "$tmp/g/moved-from.list"; rund "$old"; check test "$rc" -ne 0
"${M[@]}" push -q "$repos/org/other.git" "$old:refs/heads/main" 2>/dev/null
DESC="moved: a source that holds the blob but is declared for another repository does not help"; declare_src "org/else org/src $old"; rund "$old"; check test "$rc" -ne 0
declare_src "org/dest org/src $old"
DESC="moved: the declared, pinned source lets the old commit through"; rund "$old"; check test "$rc" -eq 0
DESC="moved: ... and says so"; check grep -q "files of the moved history are already in the declared source and were not read again" <<<"$out"
DESC="moved: ... the findings log records it as rule=moved-blob action=moved with the blob"; check grep -q "rule=moved-blob action=moved file=fixture.txt blob=" "$tmp/g/findings.log"
DESC="moved: ... the log and the message never hold the key"; check bash -c '! grep -qF -e "$1" "$2" && ! grep -qF -e "$1" <<<"$3"' _ "$age" "$tmp/g/findings.log" "$out"
DESC="moved: a source that is declared with the destination itself is ignored"; declare_src "org/dest org/dest $old"; rund "$old"; check test "$rc" -ne 0
DESC="moved: a line in the old two-field form (no pinned commit) waives nothing"; declare_src "org/dest org/src"; rund "$old"; check test "$rc" -ne 0
declare_src "org/dest org/src $old"
n=$(mq "new commit, new file with a new key line" "added.txt=another = $age")
tomove "$n"; DESC="moved: the same shape of key in a NEW file of a new commit is refused (new blob)"; rund "$n"; check test "$rc" -ne 0
DESC="moved: ... and only the new file is named"; check bash -c 'grep -q "added.txt" <<<"$1" && ! grep -q "REJECT.* fixture.txt" <<<"$1"' _ "$out"
n=$(mq "old fixture changed with another key" "fixture.txt=$(printf 'fixture = %s\nmore = %s' "$age" "$age")")
tomove "$n"; DESC="moved: an old fixture file CHANGED to add a key line is refused (new blob)"; rund "$n"; check test "$rc" -ne 0
n=$(mq "key in a new file with the marker" "added.txt=another = $age # push-guard: allow fake")
tomove "$n"; DESC="moved: the inline marker still works on new work"; rund "$n"; check test "$rc" -eq 0
n=$(mq "a new commit without a finding" "docs.txt=hello")
tomove "$n"; DESC="moved: a clean new commit on top of the moved history passes"; rund "$n"; check test "$rc" -eq 0
# a moved file put into a subfolder (same blob, new path) passes: the blob is known, the new path is not forbidden; its content is not read again
sfixture=$("${M[@]}" rev-parse "$old:fixture.txt")
"${M[@]}" reset -q --hard "$old"; mkdir -p "$tmp/mwork/sub"; "${M[@]}" mv fixture.txt sub/fixture.txt
"${M[@]}" commit -q -m "moved history: the fixture into a subfolder"; subf=$("${M[@]}" rev-parse HEAD)
tomove "$subf"; declare_src "org/dest org/src $old"
DESC="moved: a moved file put into a subfolder (same blob, new path) is accepted"; rund "$subf"; check test "$rc" -eq 0
DESC="moved: ... the skipped blob is the unchanged fixture blob"; check grep -q "rule=moved-blob action=moved file=sub/fixture.txt blob=$sfixture" "$tmp/g/findings.log"
# merge commit on top of moved history: the merge's first-parent diff (inherited fixture) is a known blob, a secret added on the merged branch is a new blob
"${M[@]}" reset -q --hard "$old"; printf 'merged = %s\n' "$age" > "$tmp/mwork/merged.txt"; "${M[@]}" add -A; "${M[@]}" commit -q -m "branch: a new key alongside the moved history"; brc=$("${M[@]}" rev-parse HEAD)
"${M[@]}" reset -q --hard "$old"; printf 'clean line\n' > "$tmp/mwork/mainline.txt"; "${M[@]}" add -A; "${M[@]}" commit -q -m "mainline: clean on top of moved history"; mainc=$("${M[@]}" rev-parse HEAD)
"${M[@]}" merge -q --no-edit -m "merge moved history with a secret from a branch" "$brc" >/dev/null; mergec=$("${M[@]}" rev-parse HEAD)
tomove "$mergec"; declare_src "org/dest org/src $old"
DESC="moved: a merge commit on top of moved history: a secret added on the merged branch is refused (new blob)"; rund "$mergec"; check test "$rc" -ne 0
DESC="moved: ... the merge names the new file, not the moved fixture"; check bash -c 'grep -q "merged.txt" <<<"$1" && ! grep -q "REJECT.* fixture.txt" <<<"$1"' _ "$out"
"${M[@]}" reset -q --hard "$mainc"; echo clean > "$tmp/mwork/cleanbr.txt"; "${M[@]}" add -A; "${M[@]}" commit -q -m "clean branch head on moved history"; cleanbr=$("${M[@]}" rev-parse HEAD)
"${M[@]}" reset -q --hard "$mainc"; "${M[@]}" merge -q --no-edit -m "merge of a clean branch on moved history" "$cleanbr" >/dev/null; mergeclean=$("${M[@]}" rev-parse HEAD)
tomove "$mergeclean"; declare_src "org/dest org/src $old"
DESC="moved: a clean merge commit on top of moved history passes"; rund "$mergeclean"; check test "$rc" -eq 0
# a CHANGED blob of a moved file is a new blob: a finding in it is refused (the fixture blob itself stays known)
n=$(mq "moved fixture changed, key added" "fixture.txt=$(printf 'fixture = %s\nchanged = %s' "$age" "$age")")
tomove "$n"; declare_src "org/dest org/src $old"
DESC="moved: a finding in a changed blob of a moved file is refused (new blob)"; rund "$n"; check test "$rc" -ne 0
# a moved (known) blob under a FORBIDDEN file name is refused: the file-name rule is still checked for known blobs
"${M[@]}" reset -q --hard "$old"; "${M[@]}" rm -q fixture.txt; printf 'fixture = %s\n' "$age" > "$tmp/mwork/.env"
"${M[@]}" add -A; "${M[@]}" commit -q -m "moved fixture content under a forbidden name"; badname=$("${M[@]}" rev-parse HEAD)
tomove "$badname"; declare_src "org/dest org/src $old"
DESC="moved: a finding in a moved file whose NAME is forbidden is refused (name rule still applies to known blobs)"; rund "$badname"; check grep -q "REJECT \[secret-file-name\] .env" <<<"$out"
# a forbidden file name is not covered by the blob waiver, even if the blob is in the pinned history
"${M[@]}" reset -q --hard "$old"; printf 'A=1\n' > "$tmp/mwork/.env"; "${M[@]}" add -A; "${M[@]}" commit -q -m "env in the old repository"; envc=$("${M[@]}" rev-parse HEAD)
"${M[@]}" push -q "$repos/org/src.git" "$envc:refs/heads/main" -f; tomove "$envc"; declare_src "org/dest org/src $envc"
DESC="moved: a forbidden file NAME is still refused (the waiver is for content only)"; rund "$envc"; check grep -q "REJECT \[secret-file-name\] .env" <<<"$out"
# the source is PINNED: what reaches it after the pin is not waivable, however it got there (a branch, a tag, a pull ref, an unreferenced object)
"${M[@]}" reset -q --hard "$old"; printf 'fixture2 = %s\n' "$age" > "$tmp/mwork/f2.txt"; "${M[@]}" add -A; "${M[@]}" commit -q -m "a key that reaches the source later"; late=$("${M[@]}" rev-parse HEAD)
tomove "$late"; declare_src "org/dest org/src $old"
DESC="moved: a blob that is only an unreferenced object of the source is refused"; "${M[@]}" push -q "$repos/org/src.git" "$late:refs/scratch/x"; git --git-dir="$repos/org/src.git" update-ref -d refs/scratch/x; rund "$late"; check test "$rc" -ne 0
DESC="moved: a blob pushed to a SIDE BRANCH of the source after the pin is refused"; "${M[@]}" push -q "$repos/org/src.git" "$late:refs/heads/side"; rund "$late"; check test "$rc" -ne 0
DESC="moved: ... also on a tag and a pull ref"; "${M[@]}" push -q "$repos/org/src.git" "$late:refs/tags/v1" "$late:refs/pull/1/head"; rund "$late"; check test "$rc" -ne 0
DESC="moved: the same blob passes once the pin names the commit that holds it (a reviewed declaration)"; declare_src "org/dest org/src $late"; rund "$late"; check test "$rc" -eq 0
DESC="moved: a pin that is not in the source waives nothing and does not fault"; declare_src "org/dest org/src $(printf 'd%.0s' $(seq 1 40))"; rund "$old"; check bash -c '[ "$1" -ne 0 ] && ! grep -q "could not run" <<<"$2"' _ "$rc" "$out"
DESC="moved: a pin that is not a commit (a tree) waives nothing"; declare_src "org/dest org/src $("${M[@]}" rev-parse "$old^{tree}")"; rund "$old"; check test "$rc" -ne 0
DESC="moved: a pin that is not a full commit id waives nothing"; declare_src "org/dest org/src ${old:0:12}"; rund "$old"; check test "$rc" -ne 0
DESC="moved: a missing source repository waives nothing and does not fault"; declare_src "org/dest org/gone $old"; rund "$old"; check bash -c '[ "$1" -ne 0 ] && ! grep -q "could not run" <<<"$2"' _ "$rc" "$out"
DESC="moved: a source name with no owner is ignored"; declare_src "org/dest src $old"; rund "$old"; check test "$rc" -ne 0
# path traversal in the source name: a repository outside the owner's directory must never be read
mkdir -p "$repos/outside"; git init -q --bare "$repos/outside/evil.git"; "${M[@]}" push -q "$repos/outside/evil.git" "$old:refs/heads/main"
for evil in "org/../outside/evil" "../outside/evil" "org/.hidden" "ORG/src" "org/src/x" "org/sr c"; do
  DESC="moved: the source name '$evil' is refused by the strict name check"; declare_src "org/dest $evil $old"; rund "$old"; check test "$rc" -ne 0
done
declare_src "org/dest outside/evil $old"
DESC="moved: control: a clean strict name outside the owner works the same way (the name check is not what refuses above)"; rund "$old"; check test "$rc" -eq 0
declare_src "org/dest org/src $old"
DESC="moved: a wiki push waives nothing"; rund "$old" GITEA_REPO_IS_WIKI=true; check test "$rc" -ne 0
DESC="moved: ... the same push of a repository passes"; rund "$old" GITEA_REPO_IS_WIKI=false; check test "$rc" -eq 0
DESC="moved: the default per-class mode behaves the same (declared source passes)"; rund "$old" SECRET_SCAN_MODE=; check test "$rc" -eq 0
newguard

# ---- the FAULT path: the scanner cannot run -> the push is REJECTED, in both modes ------------------------------------------------------------------------
clean=$(mk faultclean "app/z.txt=hello")
for m in enforce warn; do
  newguard; rm "$tmp/g/patterns.sh"
  DESC="fault ($m): patterns.sh missing rejects a CLEAN push"; check rejects secret-scan "$clean" env SECRET_SCAN_MODE=$m
  DESC="fault ($m): the message says the scanner could not run"; check grep -q "could not run" <<<"$out"
  newguard; printf 'secret_rules="x"\n' > "$tmp/g/patterns.sh"
  DESC="fault ($m): patterns.sh missing a variable rejects"; check rejects secret-scan "$clean" env SECRET_SCAN_MODE=$m
  newguard; sed -i 's/^aws-key token .*/aws-key token (unclosed[/' "$tmp/g/patterns.sh"
  DESC="fault ($m): a bad regex (awk crashes) rejects a clean push"; check rejects secret-scan "$clean" env SECRET_SCAN_MODE=$m
  newguard; printf '#!/bin/sh\nexit 3\n' > "$tmp/g/patterns.sh"; chmod 000 "$tmp/g/patterns.sh"
  DESC="fault ($m): an unreadable patterns.sh rejects"; if [ "$(id -u)" -eq 0 ]; then echo "skip  root reads anything"; else check rejects secret-scan "$clean" env SECRET_SCAN_MODE=$m; fi
  chmod 644 "$tmp/g/patterns.sh"
  newguard; rm "$tmp/g/secret-scan-allow.list"
  DESC="fault ($m): the allow list missing rejects"; check rejects secret-scan "$clean" env SECRET_SCAN_MODE=$m
done
newguard
DESC="fault: an unknown mode rejects"; check rejects secret-scan "$clean" env SECRET_SCAN_MODE=loud
rc=0; out=$(cd "$tmp" && echo "$base $clean refs/heads/main" | GUARD_DIR="$tmp/g" SECRET_SCAN_MODE=enforce GIT_DIR="$tmp/nonexistent" "$tmp/g/secret-scan" 2>&1) || rc=$?
DESC="fault: an unreadable pushed object (git fails) rejects"; check test "$rc" -ne 0

# ---- the shipped per-class default (no override): strict, token and file names REJECT, generic and the new-YAML rule WARN; every finding is logged ------------
newguard; dflt=(env); log="$tmp/g/findings.log"
s=$(mk d1 "app/k.txt=x = $pk"); DESC="default: a private-key-shaped fixture is rejected"; check rejects secret-scan "$s" "${dflt[@]}"
DESC="default: the reject line says REJECT and that only the marker waives strict"; check grep -q "REJECT \[private-key\] app/k.txt:1.*only the inline marker" <<<"$out"
DESC="default: the log has a reject line for the key"; check grep -q "repo=.* rule=private-key class=strict action=reject file=app/k.txt" "$log"
s=$(mk d2 "app/t.txt=x = $aws"); DESC="default: a token-shaped fixture is rejected"; check rejects secret-scan "$s" "${dflt[@]}"
DESC="default: the token line names the marker and .push-guard-allow"; check grep -q "REJECT \[aws-key\].*\.push-guard-allow" <<<"$out"
s=$(mk d3 ".env=A=1"); DESC="default: a forbidden file name is rejected"; check rejects secret-scan "$s" "${dflt[@]}"
DESC="default: the file-name line names the allow file"; check grep -q "REJECT \[secret-file-name\] .env:0.*\.push-guard-allow" <<<"$out"
: > "$log"
s=$(mk d4 "app/g.txt=x = $gen"); DESC="default: a generic keyword assignment is accepted"; check accepts secret-scan "$s" "${dflt[@]}"
DESC="default: ... with a WARN line"; check grep -q "WARN   \[generic-secret\] app/g.txt:1" <<<"$out"
DESC="default: ... and a warn line in the log"; check grep -q "rule=generic-secret class=generic action=warn file=app/g.txt" "$log"
s=$(mk d5 "secrets/prod.yml=db: hunter2"); : > "$log"
DESC="default: an unencrypted new secrets YAML only warns"; check accepts secret-scan "$s" "${dflt[@]}"
DESC="default: ... logged as class yaml, action warn"; check grep -q "rule=unencrypted-secrets-yaml class=yaml action=warn" "$log"
: > "$log"
s=$(mk d6 "app/g.txt=x = $gen" "app/t.txt=x = $aws"); DESC="default: generic plus token together are rejected"; check rejects secret-scan "$s" "${dflt[@]}"
DESC="default: both findings are printed, REJECT and WARN"; check bash -c 'grep -q "REJECT \[aws-key\]" <<<"$1" && grep -q "WARN   \[generic-secret\]" <<<"$1"' _ "$out"
DESC="default: both are logged, one line each"; check test "$(wc -l < "$log")" -eq 2
DESC="default: the log never holds a value"; check bash -c '! grep -qF -e "$1" -e "$2" "$3"' _ "$aws" "$gen" "$log"
s=$(mk d7 "app/c.txt=$pk # push-guard: allow fake"); : > "$log"
DESC="default: the marker still waives strict"; check accepts secret-scan "$s" "${dflt[@]}"
DESC="default: a waived finding is not logged"; check test ! -s "$log"
s=$(mk d8 "app/d.txt=x = $aws" ".push-guard-allow=app/*.txt aws-key"); DESC="default: .push-guard-allow waives a token"; check accepts secret-scan "$s" "${dflt[@]}"
s=$(mk d9 "cfg/.env=A=1" ".push-guard-allow=cfg/.env secret-file-name"); DESC="default: .push-guard-allow waives a file name"; check accepts secret-scan "$s" "${dflt[@]}"
s=$(mk d10 "app/d.txt=x = $age" ".push-guard-allow=app/*.txt"); DESC="default: .push-guard-allow never waives strict"; check rejects secret-scan "$s" "${dflt[@]}"
DESC="default: the override list works (generic enforced)"; s=$(mk d11 "app/g.txt=x = $gen"); check rejects secret-scan "$s" env SECRET_SCAN_ENFORCE=generic
clean=$(mk d12 "app/z.txt=hello"); newguard; rm "$tmp/g/patterns.sh"
DESC="default: a scanner fault still rejects"; check rejects secret-scan "$clean" "${dflt[@]}"
newguard; : > "$tmp/g/findings.log"; chmod 444 "$tmp/g/findings.log"; s=$(mk d13 "app/t.txt=x = $aws")
DESC="an unwritable log never changes the verdict (rejects as a finding, not as a fault)"; if [ "$(id -u)" -eq 0 ]; then echo "skip  root writes anywhere"; else run secret-scan "$s" "${dflt[@]}"; check bash -c '[ "$1" -ne 0 ] && grep -q "REJECT \[aws-key\]" <<<"$2" && ! grep -q "could not run" <<<"$2"' _ "$rc" "$out"; fi
chmod 644 "$tmp/g/findings.log"

# ---- ai-attribution sources the shared patterns -------------------------------------------------------------------------------------------------------
newguard
bad=$(mk "fix thing

Co-Authored-By: Claude <noreply@anthropic.com>")
DESC="ai-attribution rejects an AI trailer"; check rejects ai-attribution "$bad"
good=$(mk "fix thing")
DESC="ai-attribution accepts a clean message"; check accepts ai-attribution "$good"
rm "$tmp/g/patterns.sh"
DESC="ai-attribution rejects when patterns.sh is missing (fail closed)"; check rejects ai-attribution "$good"

[ "$fails" -eq 0 ] || { echo "$fails check(s) failed"; exit 1; }
echo "secret-scan tests passed"

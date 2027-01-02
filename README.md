# cidx

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

The guards of what may leave or enter: the scanner that finds private values in a tree, a revision or git history, and the forge's pre-receive guards that refuse a push before its content is on the forge. The letter holds the MECHANISM only; every list of private or policy values stays with the deployment that owns it and is read as input.

| Package | Kind | What |
|---|---|---|
| [`leakscan`](leakscan/) | library and program `leak-scan` | finds private values from a pattern file the caller supplies; tree, revision (`--git`), history (`--history`), sweep over a directory of repositories (`--sweep`) |
| [`guard`](guard/) | library and program `cidx-guard` | the five pre-receive hooks `secret-scan`, `ai-attribution`, `forbidden-commits`, `credential-paths`, `clean-copy` in one program; `cidx-guard patterns ai` prints one pattern of the policy file |
| [`lock`](lock/) | library and program `cflk` | locks single folders and files inside a repository, each with a key of its own; the forge only ever holds locked blocks |
| [`check`](check/) | library and program `cidx` | unified exchange check (`cidx check`): private values, built-in secrets, and REUSE-compatible licence compliance |

## leak-scan

It knows no private value. Every pattern comes from a file the caller passes (`--patterns FILE` or `$LEAK_PATTERNS_FILE`), so the file that names private things can stay private while the tool is public. A pattern file without a pattern is refused (exit 2): a scan with nothing to look for must not pass.

```sh
leak-scan --patterns "$LEAK_PATTERNS_FILE" .                       # a directory
leak-scan --patterns "$LEAK_PATTERNS_FILE" --git REPO --rev REV     # the tree of REV, the working tree untouched
leak-scan --patterns "$LEAK_PATTERNS_FILE" --history REPO           # everything a history publishes
leak-scan --patterns "$LEAK_PATTERNS_FILE" --sweep PARENT           # every repository directly under PARENT (default revision origin/main)
```

| Mode | Command | Reads |
|---|---|---|
| tree | `leak-scan DIR` | the files under `DIR` (not `.git`); a symbolic link counts as its target text |
| revision | `leak-scan --git REPO --rev REV` | the tree of `REV` through `git cat-file` |
| history | `leak-scan --history REPO --rev REV` | everything `REV` and the branches and tags within it publish (below): per kind the commits, the lines, and the first and last commit |
| sweep | `leak-scan --sweep PARENT [--history]` | one summary row per git repository directly under `PARENT` |

History mode reads the git objects, not the text of a patch, so no byte in a file, no attribute, no replace ref and no diff setting changes what it sees. It covers: every line a commit added (for a merge commit, a line that no parent has), every path a commit added or changed (also a pure rename and an empty file), commit messages, author and committer names and addresses, merged and annotated tag objects, and the names of the branches and tags whose commits are part of `REV`. A renamed file is a new path, so its lines count again. A file with a NUL byte near its start is passed over, as in a tree; LFS payloads are not in the history and are not read. Blobs are streamed, and of a file's earlier version one number per line is held, so memory does not grow with the length of the history's patches.

Pattern file (UTF-8, one directive per line, `#` starts a comment):

| Line | Meaning |
|---|---|
| `<kind> <regex>` | a pattern; `<kind>` is a lowercase word such as `host` or `address`, `<regex>` a regular expression that runs to the end of the line |
| `@ignore-path <glob>` | files whose path matches are never scanned |
| `@allow-line <kind> <regex>` | a line that matches is not reported for that kind (licence and authorship lines) |
| `@allow-in <glob> <kind> <regex>` | in the files the glob matches (`*` crosses `/`), what the expression matches is taken out of a line before that kind looks at it; the rest of the line is judged. A kind of `*` means every kind of the patterns. `cidx check` also drops a key or token finding of exactly the named kind on a line the expression matches |

A deployment that keeps its private values as a list for `grep -i -E -f` (one expression per line, blank lines and lines starting with `#` left out) gives that file with `--pattern-list FILE`, alone or beside a pattern file, to `leak-scan` and `cidx check` alike: every line is matched without regard to case and reports the kind `private-identifier`. The form is never guessed from the content. The expressions are read by the dialect below.

The expression dialect is that of the [`fancy-regex`](https://crates.io/crates/fancy-regex) crate: the syntax of Python's `re` for everything the patterns use (classes, groups, alternation, look-around, back-references, `(?i)`), with `\Z` accepted for the end of the text.

Allow-list: `.leak-allow` at the root of the scanned tree (or `--allow FILE`), one line per exception: `<path-glob> <kind|*> <reason>`. The reason is mandatory (at least 8 characters) and the file is public text: name paths and kinds, never the private value. An entry that matches nothing is reported as `stale-allow`, so the list cannot rot.

In history mode a judged finding is accepted by an entry of its own form, `@commit <full commit id> <path> <kind> <reason>`, with the path as the finding shows it (`"quoted"` when it has blanks; `<message>`, `<author>`, `<committer>`, `<tag>`, `<ref>` or `<blob>` for what is not a file) and the exact kind, never `*`. It accepts the text found there, also where the same text was committed again at that path. An entry that matches nothing is reported as `stale-allow`. It names a place, so for a repository that is public or may become public keep it in a file outside (`--allow FILE`, which replaces the tree's list) rather than in `.leak-allow`. Tree and revision mode pass these entries over; a `leak-scan` from before this form refuses a list that has one.

Output is `path:line: kind: excerpt`, sorted, with every matched string and every matched part of a path replaced by `***` (`--reveal` prints them; line 0 means the path itself matched). `--format json` gives the same findings for tools. Exit status: 0 clean, 1 findings, 2 usage or configuration error.

A long line is judged like any other, as a whole: an expression with look-around or back-references gets 16 steps for each byte of the line (at least one million). Where it gives up all the same, the line is a finding of its own, `not-judged`, naming the kind of the expression and the length of the line: never silence and never a pass. No `@allow-line` then holds for what it could not judge, and no excerpt of the line is printed. The rest of the repository is reported either way.

The scan is a text scan, not an information-flow proof: a value that is split, encoded or generated at evaluation time is not detected, and nothing the pattern file does not name is found.

## cidx-guard

Forgejo runs `hooks/pre-receive.d/*` of every repository. The program is linked there under the name of each hook (`secret-scan`, `ai-attribution`, `forbidden-commits`, `credential-paths`, `clean-copy`, `holds`) and decides from its own name; `cidx-guard <hook>` does the same by hand. The push arrives on stdin (`<old> <new> <ref>` per updated ref); exit 1 and a message on stderr refuse it, exit 0 accepts. A hook that cannot decide refuses (fail closed).

| Hook | Refuses a push whose new commits |
|---|---|
| `secret-scan` | ADD a secret: keys and fixed-shape tokens, a keyword assignment (`generic`), a forbidden file name, a new secrets YAML without `ENC[`. Waivers: the inline marker, `.push-guard-allow`, declared commits, moved history. Never prints a matched value |
| `ai-attribution` | carry AI attribution in message or identity (branches named after an AI tool are exempt) |
| `forbidden-commits` | have a commit of the generated list as an ancestor |
| `credential-paths` | add or change a file inside a runner credential directory |
| `clean-copy` | carry something of a private repository into its public twin (below) |
| `holds` | (a push to the default branch of a private repository) leave it without a true `.holds` (below) |

The policy is data beside the program, read when a hook runs (`$GUARD_DIR`, else the directory of the program): `patterns.sh` (plain `name='value'` assignments, POSIX extended regular expressions), `secret-scan-allow.list`, `moved-from.list`, `forbidden-commits.list`, and the log `findings.log` that `secret-scan` appends to. `cidx-guard patterns ai|ai-branch [--file patterns.sh]` prints one pattern, so a program outside the forge uses the same source instead of a copy. `GUARD_FORBIDDEN_LIST` points `forbidden-commits` at another list (tests only; the installed hook reads the fixed default list path, and refuses every push while that file is missing, so the installer must deliver it before it links the hook).

A pattern that cannot be translated faithfully is an error, never a silent change: an escape with a meaning of its own in grep and awk (a backslash before a letter, a digit, `<` or `>`: `\s`, `\w`, `\b`, `\<`, `\1`), a quantifier right after a quantifier (`x+?`, which is "optional" to grep and "as few as possible" to the engine) or `(?` makes the hook refuse the push, a `secret_rules` line with fewer than three fields or a class other than `strict`, `token`, `generic` does the same, and `cidx-guard patterns` exits non-zero. Write a character class instead of an escape.

### clean-copy

A public repository `cln-<name>` holds the tools of the private `<name>` beside it, never its content. The tools are changed in the public one and merged into the private one. The hook judges every push to a repository whose name starts with `cln-`; any other repository passes at once. The rules are `clean.toml` on the default branch of the **private** repository, so a push to the public one cannot widen them:

```toml
folders = [".", "src", "docs", "works"]   # "." = files at the root; the others with everything below them
types = ["rs", "toml", "md", "LICENSE"]   # endings, or whole file names
works = ["works"]                         # empty in the public one: only README.md or .gitkeep directly in it; [] = there are none
```

Everything in the private repository, now or ever, at a path these rules keep out of the public one is private: a folder nobody thought of too. Outside the `works` folders, what the private repository also has at a public path (a licence line, the word "styles") is public; a work is private wherever else it stands. The push is refused when a new commit has a path outside the rules, a symbolic link, a submodule, a Git LFS file, a file that is neither UTF-8 text nor a picture or font, a file identical to a private one, text copied from one (a whole line of 40 or more characters, or any 60 in a row, however wrapped or indented), or the name of a private file or folder as whole words (in a file, a path, a message, a tag; neither case nor accents count; paths that start with a dot give no names). Every new commit is judged, not only the last state. A wiki push is refused, and every push while the private repository or its `clean.toml` cannot be read.

A refusal names the place in the public repository, never what was found. A common word that is also a file name goes into `clean-names-ok.txt` of the private repository, one word or line per line; that file may never be in the public one. The words of the house licence (`guard/house/`: `LICENSE.md`, `REUSE.toml`) are never private.

Who wrote a commit is not judged, and neither is a commit the public repository already has: judge its whole history by hand first.

By hand, over a whole history and before anything is published: `cidx-guard clean-copy --twin PRIVATE [--repo PUBLIC] [--show] [REV]`. `--show` prints the private names it found, for your own eyes.

It does not see a paraphrase, a picture made from the content, issues or releases.

### What a private repository holds

Every private repository says in the file `.holds`, in its top folder, what it holds. A push to its default branch is refused until the file is there and true, so no answer is forgotten and none grows old, and nothing has to run at night to find out:

```toml
clean = false                             # is there a clean public version, `cln-<repository>`?
clean_why = "it holds nothing but letters"   # a no needs its reason
locked = 1                                # how many places in it are encrypted with cflk
```

`locked = 0` needs its reason too, in `locked_why`. A yes is checked (the clean version is there; so many locked branches exist, and every file in every version of them is encrypted), a no only for being true. The file and the messages never name a locked place.

Side branches may lack the file: they get it with the default branch. A public repository needs none: when an answer is missing or untrue, the hook asks the forge the way a stranger would, without a login, and lets pass what the forge shows him. Clean versions (`cln-`) and wikis have nothing to declare. When a clean version appears or a place is locked, the next push has to bring the new answer; both may come in one push.

By hand, over many repositories: `cidx-guard holds --root DIRECTORY < LIST` (one `<owner>/<repository>` a line, looked for as `DIRECTORY/<owner>/<repository>.git`; empty repositories wait). Not checked: whether the clean version is as new as the private one, and whether what git-lfs keeps for a locked place is encrypted too.

## Deliberate differences from the shell hooks

The programs reproduce the old shell guards byte for byte on every case the old ones could judge (see below). Where an old guard let a push pass because it could not judge it, this one refuses: a guard that cannot judge must reject.

| Hook | Old shell | Now |
|---|---|---|
| `ai-attribution` | read the first 2000 new commits of a ref and let the rest pass; a failing `git` call counted as "no commits" | reads every new commit; a failing `git` call (refs, `rev-list`, `log`) refuses the push with a message |
| `credential-paths` | skipped an update whose new object is not a commit (an annotated tag of a tree passed unseen) and skipped a ref when a `git` call failed | judges the tree of a tag of a tree; a failing `git` call, or an object it cannot read, refuses the push |
| `forbidden-commits` | accepted every push when its list was missing ("nothing checked") | refuses every push while the list is missing or unreadable |

## cidx check

`cidx check` runs three checks in one pass and reports each part (`pass`, `fail`, or `skipped`) alongside sorted findings:

- `private`: caller-supplied patterns run through `leakscan` (always masked). Without a pattern file it reports `skipped` unless `--require-patterns` is set.
- `secrets`: built-in generic secret shapes (strict, token, generic, and forbidden file names); matched values are never printed.
- `licence`: REUSE 3.3 compatible licence coverage.

History mode reads what `leak-scan --history` reads, for private values and secrets alike; the licence part reads the tree of `--rev`. A finding is reported once per path and text, however often it was committed, and its excerpt starts with the full id of the oldest commit that has it. A gate that publishes a set of branches and tags passes exactly that set with `--refs FILE` (one `<object id> <ref name>` per line, as it took them): their names, tag objects and histories are read by id, so a ref that moves meanwhile changes nothing; `--rev` is read too and gives the tree for the licence part and the allow-list.

What a push adds: `--not REV` (repeatable) leaves unread the commits that `REV` reaches, such as the ones the destination already has. Only commits are left out: the refs passed with `--refs` are read by name and tag object, so pass those that are new there. An entry of the `@commit` form is then never reported as stale. Without `--not` everything is read, as a first publication or a review needs it. `--report-only KIND` (repeatable) lists the findings of a kind, marked, without failing the check.

`cidx check` does not replace the guards below: it neither judges who is credited in a commit nor refuses credential directories or forbidden commits.

A binary file (a NUL byte in its first 8000) is read by its readable strings in the private and secrets parts, in a tree and in a history: runs of 4 bytes or more without control bytes and within UTF-8. Compressed, encrypted and UTF-16 content is not read. `leak-scan` does the same.

```sh
cidx check [PATH]                              # tree mode (default: .)
cidx check --git REPO [--rev REV]              # revision mode (default: HEAD)
cidx check --history REPO [--rev REV]          # history mode (default: HEAD)
cidx check --sweep PARENT [--history] [--rev REV]  # sweep mode (default: origin/main)
```

Options: `--patterns FILE` (or `$LEAK_PATTERNS_FILE`), `--pattern-list FILE`, `--require-patterns`, `--allow FILE`, `--no-allow`, `--exclude GLOB`, `--allow-licence ID` (repeatable), and `--format text|json`. Exit status: `0` clean, `1` findings, `2` usage or configuration error.

## Release target

All three programs are released as static `x86_64-unknown-linux-musl` binaries (`.cargo/config.toml` links them with the toolchain's own `rust-lld`, no C compiler): `cargo build --release --locked --target x86_64-unknown-linux-musl`. The release assets are `leak-scan-v<version>-x86_64-unknown-linux-musl`, `cidx-guard-v<version>-x86_64-unknown-linux-musl`, and `cidx-v<version>-x86_64-unknown-linux-musl`. The forge host does not share a libc with the build host, so a glibc build is not a release.

## How it is proven

`leakscan/proof/compare.sh` runs the reference program (the Python tool this replaced) and the new one on real repositories and on a synthetic tree and compares stdout, stderr and the exit status byte for byte; history mode now reads more than the reference did (merge commits, identities, tags, ref names, every path), so its history reports differ wherever those hold something. `guard/proof/old-suite.sh` runs the unchanged shell test suite of the old hooks against the program, `guard/proof/replay.sh` replays the last commits of real repositories as pushes through both, and `guard/proof/synthetic.sh` does the same for built scenarios. `cargo test` holds the ported cases (`leakscan/tests`, `guard/tests`). `guard/tests/production_shape.rs` runs the production shape end to end: the binary beside the policy files, four symlinks named like the hooks in a bare repository's `pre-receive.d`, a dispatcher script that does what Forgejo's does, no `GUARD_DIR`, and a real `git push` that is accepted when clean and refused for a secret, an AI trailer, a credential directory and a forbidden commit. `CIDX_GUARD_BIN=<path> cargo test -p guard --test production_shape` runs the same file against another binary, such as the musl release build.

## Licence

LGPL-3.0-only WITH LGPL-3.0-linking-exception (see `LICENSE` and `LICENSES/`).

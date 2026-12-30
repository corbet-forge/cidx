# cflk from the inside

For whoever changes the code. What it does for people stands in the [README](README.md), and the reason for a single step as a comment beside it. This page has what fits beside no single line: what lies where, what has to hold at every moment, in which order things are done, and what goes wrong otherwise.

## The parts

| File | What it does |
|---|---|
| `src/main.rs` | the commands. Under the name `git-remote-cflk` the same program answers git (`helper.rs`), and git also calls `cflk filter`, `cflk lfs-agent`, `cflk merge-notes` and `cflk hook` |
| `src/outer.rs` | the ordinary repository: which locked folders are open in it, locking, opening |
| `src/unit.rs` | one locked folder: its state (`look`), commit, save, laying out its files |
| `src/taken.rs` | a file is missing: did somebody delete it, or did git take it away? |
| `src/join.rs`, `src/exchange.rs` | joining what others have saved; many files change places, and a death in the middle is put right |
| `src/moving.rs` | another name or place |
| `src/ending.rs` | a locked folder becomes an ordinary one again |
| `src/older.rs`, `src/pack.rs` | older versions: out of the history of the ordinary repository, into that of the folder; many new commits in one file for git |
| `src/sync.rs`, `src/store.rs` | blocks to and from the forge; how a state lies there |
| `src/seal.rs`, `src/keys.rs` | the lock on one block (`age`); the key server |
| `src/lfs.rs` | big files |
| `src/rekey.rs` | a new key for a folder |
| `src/play.rs` | playing a film that is only at the forge |
| `src/guard.rs` | refuses commits and pushes that would carry something locked openly |
| `src/copies.rs` | several working copies of one repository (`git worktree`) |
| `src/memo.rs`, `src/place.rs`, `src/git.rs` | what this computer remembers; files on the disk; calling git |

## What lies where on a computer

In the `.git` of the ordinary repository:

| Place | What |
|---|---|
| `cflk/<number>/git/` | the open repository of one locked folder; the file `.git` in the folder points there |
| `cflk/<number>/memo.json` | what is remembered about it: its place, how far opening or locking has come, the newest state seen |
| `cflk/<number>/journal.json` | only while files change places: which one lies where, which one comes |
| `cflk/<number>/whole` | where the repositories around it stood in git's diary (the reflog of HEAD) when nothing was missing here the last time, see `taken.rs` |
| `cflk/<number>/nowhere/` | always empty: git works in it while the folder itself is gone |
| `cflk/<number>/notes/` | only until a push has arrived: big files that were sent for it. Which of them are there, the forge is asked (`lfs::arrived`) |
| `cflk/<number>/rekey/` | only until a new key has arrived: `begun.json` says what the new state will be, `notes/` which big files were sent for it, and in `store/` they lie on their way |
| `cflk/<number>/tmp-*/` | the blocks of one push or fetch, gone afterwards |
| `cflk/store/` | what the forge holds, locked. Only a copy, it can be deleted at any time |
| `cflk/unused` | the number of a locking that the forge has refused, and the place it was for. Its key is at the server already, so the next locking of that place takes it; no other one, because somebody may have got a right to that key by now |
| `info/exclude`, `config` | the lines that hide each locked place; two hooks (`cflk-commit`, `cflk-push`), and `--no-overwrite-ignore` for pulls into the branch that lies open |

And in the folder itself, only while files are written: `.cflk-new-<number>/`.

A further working copy of the repository (`git worktree`) has all of this once more for itself, in `cflk/worktrees/<name>/`, and is treated like another computer. Only the ignore list, the settings and `cflk/lock` are common to all, because git has the first two once for all of them. The way of a repository alone says which one it belongs to (`copies::spot`).

A folder locked inside another one lies beside that in `cflk/`, not in it. It hangs on the number of the outer one and the way from there (`memo::Where`), so whoever renames the outer one changes nothing in it and needs no right to it.

## Who waits for whom

Files that are only locked, never read. They are waited for in this order only, or two programs could wait for each other for ever.

| Lock | Held by | For |
|---|---|---|
| `cflk/open.lock` | `open`, `move`, `unlock` | one of them at a time; the second one gives up |
| `<number>/making` | the first locking of a folder | hours, for an archive. Never waited for: the second one gives up |
| `<number>/rekeying` | `rekey` | hours, for an archive. Never waited for: the second one gives up |
| `<number>/work` | `save`, `open`, `git` after a death | the files of a folder and git's list of them |
| `cflk/lock` | whoever changes places, ignore lists or the list of the ordinary repository | moments, never while something is sent |
| `<number>/lock` | fetch and push | the blocks of a folder |
| `cflk/store.lock` | the same, shared | only making the store anew needs it alone |

Every git that is started under `work` or `lock` holds that lock too (`Repo::hold`): a killed `cflk` may leave one behind that goes on for a moment, and the next `cflk` must not put anything right before that has ended. The push too, although it works in a second repository (`Repo::held_with`): it goes on for as long as the line needs, and whoever asks the forge meanwhile is told that nothing has arrived. What a git starts by itself does not hold it, so this is not true for somebody who kills `cflk` and its git in the same moment.

## What holds at every moment

1. **A folder is hidden and watched before anything of it is sent or laid out.** Locking an archive takes hours, and meanwhile somebody says `git add -A`.
2. **The new version lies whole on the disk before the old one goes, and what says so comes last.** Objects before the branch, files before the memo, everything before the journal goes (`place::on_disk`). The other way round a power cut leaves a branch or a memo that speaks of something that is not there.
3. **Files are swapped, never written over.** `rename` over a file throws away what an editor has saved there in that moment. So the two change places in one step, then the old one is looked at, and when it is not the expected one it goes back.
4. **A missing file is not a deleted one until it is known who took it.** Git takes files away when the repository around is switched to an old version, `cflk` while it joins, and a killed `cflk open` had not laid them out yet. `Look::gone`, `Unit::taken`, `Memo::laying` and the journal say which it was, and nothing is saved before that is clear.
5. **Nothing is guessed.** What cannot be read is an error, not "empty" or "no" (`git::what_lies`, `Repo::yes`): a wrong guess deletes something here for everybody. A folder whose memo is gone, while its lock or a branch is still there, stops every command (`copies::none_lost`), because nobody else would keep it out of the repository around it. A line in the forge's list that has another form is not a branch that is missing there (`git::listed`). And what this computer remembers of the forge (`refs/remotes`) counts for nothing: before each push the forge is asked (`guard::To::asked`), also for the newest state of each locked folder and for those that this computer has not heard of yet, and when one of them cannot be read here, nothing goes: only that state says which name the folder had when it was open. There is no cheaper sign for it: after `git pull origin main` everything on this computer looks as new as it can. Who has no right to one is the exception (`guard::To::since`): that may stay so for ever, and he goes on working. The key server says the same to somebody whose login has run out; so before that counts, it has to let him open something else: what is locked here already, or is on its way to the forge (`keys::lets_open`).
6. **What comes from the forge was written by somebody else.** Every word of a head is checked before it gets into a call of git (`store::check`), and also before it is sent. A state older than one that was seen is refused, a block of another state does not fit to the head (`Head::b`, `Head::l`).
7. **This computer locks only for the emergency keys of its own settings**, never for one that a folder brings along; and takes no address, token or key from a repository.

## The order of the big steps

**Lock:** new number, repository and memo → hidden, guard → commit in the folder's repository → key at the server → blocks to the forge → pointer in the folder, taken out of the list of the repository around it → over. An error before the forge has anything takes all of it back, unless big files have been uploaded. After a death, and from the forge on, the same command goes on where it was (`Memo::locking`).

**Save:** `look` → is anything missing or open around it? → rules for big files → commit → guard → push. When somebody was faster, theirs is joined and it is tried again.

**A push** (`sync::send`): big files first, and before each group of them the forge is asked whether the folder still has the same keys (`Unit::same_keys`), or a computer that has not heard of a new emergency key would send a film for the old one → a pack with what the last block does not hold, together with smaller blocks before it (so there are few, and each byte is sent only a few times) → a new commit without parent that names the old blocks again → pushed only if the branch still stands where it was seen. Never with a `+`: that lifts this condition.

**Open:** the new state of all folders in one request → new blocks → new places → join, or lay out → big files last, all at once.

**Join** (`join.rs`): git computes the tree and writes no file → the new files are written aside → journal → swap one after the other → git's list → branch → journal away. A death before the branch has moved: everything of ours goes back. After that: only the end is missing. Everything is known again by its number on the disk, size and time (`place::Mark`), not by its content: rules for line ends or big files change what git calls a content.

**Unlock** (`ending.rs`): save and join, all big files here → the last state is sent, and its head says that it is the last one (`Head::ended`) → what is locked in it hangs on what lies around it → pointer and ignore lines away → its files into the list around it → over (`Memo::over`; the repository of the folder stays, with its older versions). `Memo::ending` stands during all of it: the guard lets these files through, and after a death the next command goes on. For everybody else the ended folder stays as it is, hidden and open, until the forge has the ordinary one in the repository around it, and that brings it. Only the commit that brings the folder where there was none tells that (`Around::comes`), and only when the forge has just answered. One in another working copy, or in a fork, does not count, both may be gone again tomorrow. And many a branch has brought something to that place before it was locked: so the last state names those that there were until then (`Head::before`), and they do not count either. Git would write over hidden files, so `cflk open` takes them away just before, and only when each of them is saved (`Unit::clear`: first their marks, then the look, or what is written in between would go with them). A file of which git says nothing because somebody has told it so (`unit::unseen`) counts as not saved. A head that has ended has the form 2, because 0.2 would not see the word and go on saving.

**Older versions** (`older.rs`): one way through all old commits, the ones before first. Each folder that lay at the top is cut once (`Cut`): that gives it without the place, and what lay there. From that come two lines of new commits, by one rule (`Left`): a commit that changes nothing of what counts goes, unless it joins two lines that are both still there. Both are written as packs that nobody knows yet (`pack.rs`; one process for each of 50,000 commits would take an hour). Then: the locked part goes into the repository of the folder, and a merge that changes no file joins it → to the forge, by the name of the branch that it was joined into, in one push with what everybody's guard has to know (`Head::older`) → a look whether the forge has all of it now (`older::arrived`): somebody may have done something else in the folder meanwhile → the open part, and git itself is asked whether it is right (`Plan::check`) → second names for the old and the new (`refs/cflk/before/…`, `refs/cflk/after/…`) → all branches in one step of git, each only if it still stands where it was seen → a look for branches that have come up in the meantime (`still_old`), because git asks nobody before it makes one. After a death before that step the same command begins anew; from the same old commits come the same new ones.

- The merge names the old versions first and the locked state last: `git blame` goes along the first one that has the line, and so it names who wrote it and not who locked it.
- A branch that only the forge has gets no branch here: its new history waits under `refs/cflk/after/…/forge/` for the push.
- The guard goes by commits, not by files: `Older::first` are the first old ones that held the place, and every later one has one of them before it. `Older::instead`, what came in the place of those at the forge, ends the search, so that a push costs the same in a large repository. It also says that everything before it was open at the forge already; otherwise the push of the new history would be refused for every file that lies in the locked folder too. As long as the forge has the old history itself, everybody goes on with it.
- What is clean for one folder is not for all: when a second one is taken out later, or by somebody else at the same time, `Older::instead` of the first still names commits that hold the second one openly. So the guard looks at each of these with the eyes of all folders (`Old::all_clean`), and by their places too: taking the one out gives the commits of the other one new numbers, which nobody has written down. Only what still stands openly in the history that the forge has does not count there. Everybody goes on with that history, also whoever has just taken something else out of it.
- In a clone in which nothing is open the guard only works when it is set for the whole computer, and then it comes by in every repository. So it first looks whether this clone has heard of anything locked (`To::heard` in `guard.rs`), and asks nobody where it has not.
- `git rebase` and `git cherry-pick` make an old commit anew, and no list of commits knows that one. Where the folder is open, its content tells it. Where it is not, only its place does: `Older::places`, for whoever has a right to it and has not said `cflk open` since.
- What the forge has of the locked big files it is asked for each of them, not concluded from the notes (`sync::Again::Big`): the open ones are the last that could make good a lost one, and they may be cleared away afterwards.
- What the guard goes by has to be the newest: the state that the forge has named for this push, or a later one (`Head::turn`). A copy of the forge that lags behind may hand out something new that does not know of the last rewriting yet.
- When two people have changed the lists of `Older` before the one had heard of the other, they are joined as sets (`Older::joined`): what one has taken back is gone, what one has added stays. If one list replaced the other, nobody's guard would know what is missing.
- Once the folder is an ordinary one again its place is free (`Far::why`), and what was taken out of the history before that still stays out, also where nobody has fetched anything since then (`To::heard`).
- `--back` after somebody else has taken another name of the same folder out: the history that this computer had made still holds that one, so nothing goes on from it, and what everybody's guard knows stays as it is.
- An interrupted run leaves a folder `tmp-…` with packs behind, and names under `refs/cflk/`; the next one clears both away.

**A new key** (`rekey.rs`): the key server makes a new version of the folder's key → `begun.json`, with a new name key → big files, locked anew under the new names → a push like every other, with everything in one fresh pack and only if the branch still stands where it was seen → `rekey/` goes. Four things hold it together:

- The old versions of the key still open. So the forge has something at every moment that everybody can open, and a death anywhere costs at most one more version of the key.
- The big files go without `<number>/lock`, or nobody could save here for days. So the state at the forge is another one afterwards, and it is taken in and looked through again, until nothing is left to send and the push succeeds.
- The notes hang on the name key. So those of a new state are never taken for those of the old one, nor for those of another new state.
- When somebody else has given the folder a new key since (`Begun::instead`), what was sent from here counts for nothing any more. It may be locked with a version that opens nothing, because an operator has raised `min_decryption_version` after theirs.

## Big files

Inside, a big file is what git-lfs makes of it: a note in git, the content beside. At the forge its locked form is an ordinary LFS file of the repository; `l/` holds the way from one to the other, by a keyed hash.

- Two filters: `cflk`'s own calls of git use `cflk filter`, which only computes the note. `git add` goes through git-lfs, because that keeps a copy, and the file may change before it is sent.
- Notes are replaced by the files afterwards, all at once (`lfs::bring`); one by one each would cost a journey, and git would hold a film in memory.
- A note counts only when it is to the letter what git-lfs writes. Everything else is somebody's text.
- A rule for a new kind of big file changes the form of all files of that ending. Five places have to know that: `stage` (renormalises, also what somebody has noted by hand before), `join` (joins once more by all rules), `guard` (a note and its file are the same content), `lfs::merge` (git must not put its marks into notes), and `look`: the rule for a single file lies beside its repository and holds as soon as somebody else's first big version arrives, before the two are joined.

**Playing** (`play.rs`): `age` locks 64 KiB at a time, so any part of a film can be opened without the ones before it. A player only knows files and web addresses; so `cflk` is a web server for this one player, on 127.0.0.1 and with a way in the address that nobody can guess. Three things lie one behind the other: `Film` answers the player, `age` opens what it reads, and `Pieces` looks to it like a file but fetches 2 MiB at a time from the forge, a little ahead.

- Git-lfs fetches whole files only, and it does not lend its address and login to somebody else (a transfer agent named `basic` is ignored). So `Forge` asks in its words, with the address from `git lfs env` and the login from `git credential`.
- The login goes to the forge and never to another place that the forge names, nor along when it sends us on.
- The end is looked at before the player starts: `age` marks the last piece, so a film that was cut off does not begin.
- A piece that could not be had is asked for again when somebody wants it the next time.

## What surprises in git

| | |
|---|---|
| `git merge` writes files in place and over ignored ones | so only `git merge-tree` is used |
| Its usual way to compare lines takes minutes for long exports | `diff-algorithm=patience` |
| `git config --global` shows one of two personal files | all settings are listed with their origin |
| Names with umlauts come in quotes, with `--format` even after `-z` | `-z` everywhere, no `--format` for names, and names are bytes |
| An unknown answer code | 0 and 1 are answers, everything else is a git that could not work |
| A killed git leaves `index.lock` | `core.lockfilePid`, so that a dead one can be told from a living one |
| `git add` with a list of names compares each of them with every file | `update-index --stdin`, or an archive of 100,000 mails takes minutes longer |
| `cat-file --batch-check` looks twice for each object that is not there | with many names the guard lists all that there is instead (`--batch-all-objects`) |
| An object file that a power cut left empty counts as there, and is never written again | the README says how to get a folder anew |
| `git diff-tree --stdin` prints each pair it was given, leaves out the last one when its line does not end, and takes no pattern while `GIT_LITERAL_PATHSPECS` is set | `Plan::check` compares the whole answer with the whole question |
| `git pack-objects` and `git index-pack` wait for each other when nobody reads | one thread writes the list, then both are waited for |
| Settings of a person change what commands print | plumbing commands, and `tests/settings/odd` |
| Hooks go on after one has refused, and git-lfs then sends big files openly | a refusal ends the `git push` itself |
| `git rev-list --objects` names each content once, and none that the other side has already: not an empty file at the place of something locked, not a form that was copied there | the names at these places are asked for apart from that (`at_the_places` in `guard.rs`) |
| A question about places (`git rev-list -- <place>`) follows only the side of a merge that is like it there, and says nothing of what came and went on the other one | `--full-history`, wherever something must not be missed |
| `git ls-files`, `git status` and `git diff` say nothing of a file that was changed after `git update-index --assume-unchanged` or `--skip-worktree` | `unit::unseen` asks for these before anything is taken away, and `unit::all_seen` before a whole folder is handed over. And before a file goes for good it is read once more (`Unit::all_saved`), because git itself knows it only by its size and its time |
| Git waits for ever for an `ssh` that has connected and hears nothing more | the guard gives it an end to the waiting (`ssh_that_gives_up`) |
| `git --git-dir=<it> push` calls the hook in whatever folder that was typed in | `Outer::of_hook` goes by the repository that git was told, not by the one around the folder |
| `git lfs push` names only the first big file that is missing of each hundred it asks for | the rest is asked for once more, one by one, until nothing is missing (`lfs::lacking`); or `cflk tidy` clears away the last copy |

## Tests

`cargo test` runs everything once, with parts chosen by chance. More of it:

| | |
|---|---|
| `CFLK_KILLS=all cargo test --test kills --test join` | death at every single step; takes its time. Two of the four kinds need `strace` |
| `CFLK_MOMENT="…"` | one of these alone, by the name that a failure prints |
| `CFLK_DAYS=200 cargo test --test everyday` | days of ordinary work by chance; `CFLK_DAY=<number>` repeats one |
| `CFLK_STORMS=50 cargo test --test storm` | several programs at once, killed now and then; `CFLK_STORM=<number>`, `CFLK_STEPS` |
| `CFLK_FROM=<number> cargo test --test older every` | other histories by chance, from this number on; a failure names its own |
| `cargo test --release --test older -- --ignored --nocapture` | how long older versions take, `CFLK_COMMITS=100000` |
| `CFLK_SETTINGS=tests/settings/odd cargo test` | everything with strange settings of git |
| `CFLK_SETTINGS=tests/settings/computer cargo test` | everything on a computer where the guard looks at every push |
| `CFLK_LANGUAGE=de cargo test` | everything with a git that speaks another language |

For every repair there is a test that fails without it. Whoever adds one takes the repair out once more and looks whether that is so.

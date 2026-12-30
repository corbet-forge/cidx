# cflk: folder lock

Locks single folders, and single files, inside an ordinary Git repository. Each has a key of its own in a key server (OpenBao or Vault). On the computers of the people who may read it the folder lies open and is worked with as always; the forge, its copies and its backups hold locked blocks and learn neither content nor names.

```sh
cflk lock contracts                 # a folder; or a single file; or a folder inside a locked folder
cflk lock --older contracts         # its versions from before the locking too: says what that means, `--yes` does it
cflk open                           # on another computer: opens everything this person has the right to
cflk open contracts/scan.pdf        # where big files are left out until they are wanted: fetches this one
cflk play films/summer.mkv          # watches a film that was left out, without fetching it as a whole
cflk save -m "new draft"            # commit and push, joined with what others did; or git itself: cd contracts && git commit … && git push
cflk status
cflk move contracts papers/old      # another name or place, here and for everybody
cflk unlock contracts               # an ordinary folder again, for everybody
cflk rule contracts                 # the exact lines for the key server that give somebody the right
cflk rekey contracts                # a new key: all of it is locked anew and sent again
```

## In one sentence

A locked folder is a small Git repository of its own whose content reaches the forge only as locked blocks.

| Question | Answer |
|---|---|
| Where is the open repository? | in `.git/cflk/<number>/git` of the repository around it; a `.git` file in the folder points there. So history, merging, blame, branches all work inside |
| What does the repository around it show? | nothing: the folder is on its ignore list on this computer (`.git/info/exclude`), and there is no trace of it in what is committed |
| A folder in a locked folder? | the same thing again, with its own key. Who may open the outer one sees only one more unnamed block |
| What does the forge hold? | one branch `cflk/<number>` for each locked folder, beside the ordinary ones. So every clone, mirror and backup of the repository has the locked blocks too |
| How much bigger is it? | some 2 kB for each block: 0.1 to 5 % more than the same history in plain Git, big files 0.025 % |
| What does the key server do? | it wraps and unwraps the small random key of each block. The folder's key never leaves it, the content never goes there |
| And if the key server is lost? | everything is also locked for an emergency key, see below |

## What the forge can still see

The repository's name, how many locked folders there are, how many blocks and big files each has and how large they are, and who pushed when. Not: names of folders or files, commit messages, authors, dates of commits, or whether a file it knows lies in there.

What it can do: refuse, or hold something back. A changed or swapped block does not open. An older state is refused by everybody who has seen a newer one; somebody who opens a folder for the first time cannot know.

## Against quantum computers

Whoever copies the blocks today must not be able to open them in twenty years. The content is locked with ChaCha20-Poly1305 and the folder keys are AES-256: a quantum computer does not help against either. The emergency key is a pair of ML-KEM-768 and X25519, so both would have to fall. The connection to the key server is TLS 1.3 with the key exchange X25519MLKEM768, and nothing else is offered: an older server is refused, not silently accepted. `git config --global cflk.classicTls true` allows it.

## Setting up a computer

`cflk` in the `PATH`, and beside it the same file under the name `git-remote-cflk` (a link). For big files also [git-lfs](https://git-lfs.com). Git from 2.54 on, or the guard below is not asked. Then, in the environment or with `git config --global` (settings of a repository are never read for this, whoever can change a repository could send the keys elsewhere):

| Environment | git setting | What |
|---|---|---|
| `BAO_ADDR` | `cflk.server` | address of the key server; `https://`, except on this computer itself |
| `BAO_TOKEN` | `cflk.tokenCommand` | the token, or a command that prints one (asked again when it runs out on the way); else `~/.vault-token` |
| `BAO_CACERT` | `cflk.ca` | certificate of the key server when the system does not know it |
| `BAO_NAMESPACE` | `cflk.namespace` | the namespace in the key server, if the keys lie in one |
| `CFLK_MOUNT` | `cflk.mount` | the name of the `transit` engine, if it is another |
| | `cflk.remote` | in the settings of the repository: which remote is the forge, when there are several and none is called `origin`, or `origin` is your fork |
| | `cflk.player` | the command that `cflk play` starts, else mpv, vlc or the browser, whichever is there |
| | `cflk.emergency` | public emergency key (`age1pq…`, from `age-keygen -pq`), one line for each; without one nothing is locked |

Rights are given in the key server, with the lines `cflk rule` prints: `decrypt` to read, `encrypt` as well to change. Who locks new folders also needs `create` and `update` on `transit/keys/+` and `update` on `transit/encrypt/cflk-*`, because the new key's number is not known before. That opens nothing, but it lets them change: whoever has it and may push to the repository can write into every locked folder. So give it to few, and to everybody else `encrypt` for single folders. Never write a star into a `decrypt` rule for somebody else, it would open every folder. Never raise `min_decryption_version` of a key, except to the number that `cflk rekey` has given you: the older blocks would open only with the emergency key.

Two things follow from how rights work here. Whoever may read a folder and may also push to the repository can change it, whatever the key server says about `encrypt`: they know the keys of the blocks they have read. And whoever may push to the repository can take away a locked folder there, or put one of their own at another place; `cflk status` names the number of each open one. What they cannot do is get at your other files that way: a folder is only opened where nothing else lies, a single locked file brings no neighbours along, and nothing is locked for an emergency key that is not set on your computer.

A right that is taken away opens nothing any more from that moment. What the person has opened before stays with them; nothing can change that. But they still know the keys of the blocks they have read, and as long as they may push to the repository, they can write with them. A new key and the step after it end that, see below.

## The guard

The ignore list keeps a locked folder out of the repository around it. But a locked file that is copied or moved out by hand, or `git add -f`, would go past it. So git asks `cflk` before each commit and each push in a repository that has something locked in it (hooks in the settings of this one repository; others stay as they are). It refuses five things:

1. something new at the place of what is locked,
2. the same in a locked folder that was moved or copied by hand; it is known by its `.git` file, whatever was changed in it since,
3. the same content as a file in a locked folder, any version of it, saved there or not, under whatever name and, for a text, with whatever line ends, unless the repository holds it openly already, in whatever form,
4. a new file with the ending of a single locked file that is missing from its place: it may be that one, renamed and changed,
5. the old history of a folder whose [older versions](#older-versions) were locked.

Whoever means it switches it off for this one command: `git -c hook.cflk-commit.enabled=false commit …`, `git -c hook.cflk-push.enabled=false push …`. Not with `--no-verify`: before a push that switches off git-lfs too, and the big files stay on this computer. Without `cflk` in the `PATH` git refuses every commit there.

Before each `git push` it asks the forge what that has, and for the newest state of everything locked: somebody may have locked another folder since, given one another place, or taken older versions out of the history, and `git pull origin main` says nothing about that. That is one question, about half a second. No answer within a minute, no way to read the newest state (the key server does not answer, your login there has run out, or the right was taken away), a locked folder that the forge has lost: then nothing goes out. `cflk save` does not need that question.

**For a whole computer.** These hooks stand in the settings of the clones in which something locked was opened. Whoever has just cloned a repository has none, and does not see either that something in it is locked: there is no such folder, and what is written at its place would go out openly. With these two settings the guard looks at every push on the computer:

```sh
git config --global hook.cflk-push.event pre-push
git config --global hook.cflk-push.command 'cflk hook pre-push'
```

It asks the forge only where the clone has heard of something locked (`git clone` and `git fetch` bring that). A clone that gets only some of the branches never would, as after `git clone --depth 1` or `--single-branch`, so there it asks at each push whether there is something (about half a second). Anywhere else it takes about two hundredths of a second and leaves nothing behind. With a fork the forge has another name than `origin`: the one that something locked was fetched from counts, or the one that you name with `git config cflk.remote <name>`. In a clone in which nothing is open it goes by the place and by the old history; the content of what is locked it does not have there to compare. Programs that push without the `PATH` of your terminal need the whole path of `cflk` in the second line: git refuses a push when a hook cannot be started.

It is there against accidents, not against a person who wants to, and it has limits:

- A changed copy of a file from a locked folder is an ordinary new file. And the other way round: what is short may be the same by chance, as two links to a file of the same name; that is refused too.
- Only git itself asks, from 2.54 on. A program with a git of its own (some editors have one) may not.
- `git stash -u` and `git stash -a` do not ask either. What they take lies openly in the repository on this computer until the stash is dropped, and `-a` takes single locked files too, as it takes all ignored ones.
- What the other side has already may go there again, only not at the place of something locked.
- Without the setting for the whole computer it looks only in a clone in which something locked is open, or was. In any other one nothing holds back an old history, or a new file at the place of something locked. With it, a clone still knows nothing of a repository that it has never fetched from. And whoever has no right to a folder is not told what lies in it, so not held back either. The key server says the same to somebody whose login has run out: where nothing is locked yet, nobody can tell the two apart.
- A refused push also ends the `git push` that it belongs to (the shell says `Terminated`, or the exit code is 143), because git would go on to git-lfs, and that would send the big files all the same. This works on Linux only.

## The emergency key

Its public half stands in the settings; the secret half belongs into a password manager, or wherever you keep what must never be lost, but not only onto the forge or the key server that it stands in for. It opens everything that was locked while its public half was set. With this program, on any clone:

```sh
CFLK_EMERGENCY_FILE=/path/to/the/key cflk open
```

Without this program, with `git` and [`age`](https://age-encryption.org) alone:

```sh
git clone --mirror <address> r.git; cd r.git; git for-each-ref refs/heads/cflk        # the locked folders
git cat-file blob refs/heads/cflk/<number>:h | age -d -i KEY                         # the head: "place", "refs", "blocks" in order
git init --bare --object-format=$(git rev-parse --show-object-format) ../open.git    # then for each block, in the order of the list:
git cat-file blob refs/heads/cflk/<number>:b/<name>.0 | age -d -i KEY | git -C ../open.git index-pack --stdin --fix-thin
git -C ../open.git branch main <the commit that "refs" names>
```

A block of several parts (`.0`, `.1`, …) is put together first. A big file is a Git LFS file: its note under `l/` names the locked form. Files that are not text go that way from 1 MiB on, with all others of their ending; text from 64 MiB on.

This key opens, but does not say who locked something. Whoever may push to the repository and knows its public half can lay blocks there that open only with it. The key server's way does not have that gap. So after a loss compare what the emergency key brings with what somebody still has open.

## A new key

`cflk rekey <folder>` has the key server make a new version of the folder's key, locks everything in it anew, for the emergency keys that are set on this computer, and sends it again. After that the forge names nothing any more that was there before. That is due when somebody may have kept a key: an emergency key has come into the wrong hands, somebody has got at the key server itself, or somebody who has lost the right to the folder may still push to the repository.

- **What it costs.** All of it is sent once more, and the forge needs room for it twice until it cleans up. Forgejo does that only when it is told to (`cron.git_gc_repos`, and `cron.gc_lfs` for big files), and GitHub keeps every big file as long as the repository exists. The program first says how many big files that is and how many MB. One that is not on this computer is fetched locked, and is never open on the disk.
- **It may take days, and break off.** The same command goes on from there, and no big file is sent twice. Until the end everybody has the whole old state and works on with it, here too; what is saved meanwhile gets the new key as well. The others get it with their next `cflk open`, without fetching a big file again.
- **A new emergency key.** First set its public half on every computer and take the old one out, then `cflk rekey` for each locked folder. A computer on which it is not set yet reads on, but saves nothing in such a folder.
- **Folders locked inside it** have keys of their own and stay as they are; the program names them.
- **The right to it** is `update` on `transit/keys/+/rotate`. It opens nothing. Without it the program changes nothing and prints two things: the line for the rule, and the one command with which somebody who may do that makes the new version; after that the same `cflk rekey` goes on.
- **The step after it.** The key server still opens what was locked before: old copies (backups, mirrors, what somebody has fetched) for everybody who has the right to the folder; and whoever has kept the keys of old blocks and may push to the repository can still write with them. An operator ends both by raising `min_decryption_version` of the folder's key to the number that `cflk rekey` prints. From then on old copies open only with the emergency key; a lower number takes that back.
- Nothing helps against somebody who has an old copy and an old emergency key: what they have, they have.

## When the forge has lost something

Every clone has the blocks, as they were when it last fetched. `cflk lock <folder>` where the folder is open puts back what the forge no longer has; `cflk save` adds what came later. When the forge was set back to a copy from before a new key, and `min_decryption_version` has been raised since, nobody can open what it has: an operator lowers the number, `cflk lock <folder>` puts the newer state there, and the number goes up again. From any other clone, without any key: `git push origin refs/remotes/origin/cflk/<number>:refs/heads/cflk/<number>`.

## How it lies there

The branch points to a commit without parent, author or real date, with `h` (the head), `b/<name>.<part>` (blocks: Git packs, in parts of 48 MiB) and `l/…` (notes for the big files, under a keyed hash). Every one of them is an [age](https://age-encryption.org/v1) file with two locks: the folder's key, bound to exactly this folder and this name, and the emergency key. The head also names all blocks and all notes of its state together, so none can be taken away, exchanged or put beside them without being noticed.

A change adds a small block. Blocks grow like the digits of a number: a new one takes in its younger neighbours that are less than twice its size, so there are few blocks however often is saved. The new state names the old blocks again, and only new bytes are sent. A push succeeds only if the branch still stands where it was read; otherwise the other person's change is taken in first.

## Before you lock

- **Older versions.** Locking a folder that was committed openly before does not change the past: its old versions stay readable in the repository's history. The program says so. Lock a folder before the first content goes in, or lock [its older versions](#older-versions) too.
- What an ignore list of the repository names in the folder stays out of it, and so on this computer only; `cflk lock` says what that is. When the list names the folder itself, everything in it is locked.
- An archive takes its time over a slow line. From the first moment on the folder is hidden from the repository around it and guarded, and `cflk status` shows that it is not locked completely yet. When the way breaks off, the same command goes on from there. Until the end git-lfs needs room for a second copy of every big file; opening needs none.
- Only branches and tags are kept, and only what is on a branch is saved.
- What was noted for the next commit (`git add`) would be lost when the repository around it lets go of the folder, if the file has changed since then or is gone. `cflk lock` begins nothing then and names the file.
- `cflk lock` begins nothing either, nor does `cflk unlock`, while git was told to say nothing about a file in there (`git sparse-checkout`, `git update-index --assume-unchanged` or `--skip-worktree`), and it names the file. What is left out on this computer would stay open after the one, and be missing for everybody after the other.
- Beside a single locked file, the names under which editors keep copies of it (`report.bak`, `report~`, `.report.*` and the like) are hidden from the repository around it too, also when something else has such a name.

## Older versions

What was committed openly before a folder was locked can still be read in the history of the repository. This locks it too:

```sh
cflk lock --older contracts          # says what it would do, and changes nothing
cflk lock --older contracts --yes
```

1. What the history holds of the folder becomes the older part of its own, locked history, with the same files, authors, dates and messages; `cflk git contracts log` and `blame` show it. Big files go along, and those that the forge has lost in their locked form are sent again; `cflk git contracts restore --source=<commit> <file>` brings an old one. All of that is at the forge, locked, before anything else is changed.
2. The repository gets a history in which the folder never was, in all branches and tags, also those that only the forge has. Commits in which nothing else was changed go. All others keep author, date, message and order. What lies before the first version of the folder keeps its number too; everything after that gets a new one, and loses its signature if it had one.
3. The forge hears nothing of the second step by itself. `cflk` prints the `git push` for that, because it takes the old history away from everybody. It goes over with all branches or with none (`--atomic`), and the forge refuses it when somebody has pushed something meanwhile. A branch that is protected against such a push has to be opened for it.

So first everybody pushes what only he has. Then one person does this. Then all others go over, in each clone and on each branch: `git fetch`, `git reset --keep origin/<branch>`; or a new clone. A `git pull` would join the old history with the new one again; the guard refuses to push that, on every computer that has this folder open, or another one of the repository and a right to this one.

- `--back` goes back here, before the push and after it. `--clear` lets go of the old history, once the forge has the new one, and some weeks later git clears it away. Until then `git log --all` still shows it.
- What was open once stays known to everybody who has read or cloned it. A forge keeps old versions for a while as well: under their number, in its caches, in forks and in pull requests, and in its store the big files that lay there openly. Some clear them away only when they are asked; GitHub's support does.
- It refuses, and says why: something that is not committed, an unfinished merge or rebase, a clone without the whole history, another working copy that has one of these branches open, something at the forge that is not here yet.
- When the folder had another name in those days: `--was <old path>`. One name at a time, each with its push and `--clear`. What lies in it with a lock of its own goes first, by the same command.
- It leaves as they are: numbers of old commits that somebody has written into a message, `git notes`, `git stash`, and remotes other than the one that `cflk` uses. A place where something of another kind once lay, a file that became a folder, it refuses.

A history of 50,000 commits takes some ten seconds.

## Every day

- Git holds what is on an ignore list for worthless, and it asks nobody before it writes over it. So when the repository around it brings open files to the place of a locked folder, they go over the ones with the same names in there, also over work that is not saved. That happens when a version from before the locking is checked out, and when somebody who cannot see the locked folder commits files at that place and they are pulled. What was saved is safe: `cflk save` notices it, says how to get it back, and takes nothing of it in. So save before you switch to an old version. A `git pull` that only has to go forward refuses instead of writing over them, because `cflk` sets that for the branch that lies open (`branch.<name>.mergeOptions`); for a real merge and a rebase git has no such setting. When git has taken files away with it on the way back, `cflk open` lays them out again, and `cflk save` does not take that for deleting: it asks for a clear word (`cflk git <folder> rm --cached <file>`). Whether it was git it sees in git's own diary of the repository around it (`git reflog`), so what you delete and rename yourself needs no such word. Only when all files are missing or have other names now it always asks. One thing the diary does not say: that somebody has told git to put single files of an old version there and to take them away again (`git restore`, `git checkout <commit> <file>`). That counts as deleting. So `cflk save` names what goes, and `cflk git <folder> restore --source=HEAD^ <file>` brings it back.
- The same rule of git inside a locked folder: a file there that is on an ignore list is on this computer only. When somebody else saves one of the same name, `cflk` joins nothing until yours is moved away; `git pull` in there would write over it.
- `git clean -fdx` leaves a locked folder alone, but deletes a single locked file, as it does with all ignored files. `cflk open` brings back what was saved.
- Where git-lfs is told to leave big files out until they are wanted (`git lfs install --skip-smudge`, or `GIT_LFS_SKIP_SMUDGE=1`), `cflk open` leaves them out as well: only their notes lie there, some hundred bytes each. `cflk open <file or folder>` fetches the ones you name. A newer version of one comes as a note again. Git's own commands inside a locked folder go by the variable only. A note that somebody moves in from another repository, or from one locked folder into another, is not saved, and `cflk` names it: fetch the big file first, then move that.
- A film that was left out can be watched all the same: `cflk play <file>`. It asks the forge only for the parts that are watched, opens them in memory and gives them to a player on this computer (`mpv` or `vlc`, or the one in `cflk.player`); `cflk` writes nothing of the film onto the disk, and neither do these two by themselves. Jumping to another place takes about a second. When neither of them is there it opens in the browser, which is told to keep nothing, but may put parts of a film into files of its own while it plays; `cflk` says so then. It goes as well for music and for all else that the player can show. The forge needs an `https://` address for its big files and has to give single parts of them, as Forgejo does.
- In a locked folder lies a small `.git` file, and with big files in there a `.gitattributes`, which says what is kept as one. Both are needed; whoever deletes them has them back after the next `cflk save`.
- When both sides changed a file, `cflk save` stops until somebody has decided and said so with `cflk git <folder> add <file>`, also for films and scans. Those cannot be joined: yours stays in its place, and `cflk git <folder> checkout --theirs <file>` takes the other one. Of the `.gitattributes` in a locked folder the lines of both stay, and git goes by the last one that fits.
- A program that has a file open while a newer one arrives goes on writing into the old one. `cflk` looks at the old ones once more at the end and keeps beside it what was written until then; what comes later is gone. So close a document before you fetch, as with git.
- After somebody else has locked a folder that was open before: first `git pull`, then `cflk open`.
- When something locked is moved by hand, alone or with the folder around it (`git mv`), it lies there with everything in it, but `cflk` still has the old name. `cflk status`, `cflk save`, `cflk open` and the guard then say where it lies and which `cflk move` tells everybody. A folder is known by its `.git` file, a single file only by its name.
- `cflk move` tells the forge the new name. For the others the folder moves with their next `cflk open`. When something of theirs lies in the way there, theirs stays where it is and is kept up to date there. Nobody sees the place of a folder that he has no right to, so two may get the same one; `cflk open` says so, and `cflk move` parts them.
- A further working copy of a repository (`git worktree add`) is like another computer: `cflk open` opens the folders there once more, and what is saved in one comes into the other with its next `cflk open`. What the first one has is copied from there, not fetched. `git worktree remove` would delete unsaved work in a locked folder without a word, as it does with everything that is ignored. So `cflk` tells git to keep such a working copy before anything is opened or locked in it, and only a person lifts that: `cflk save && git worktree unlock .` in there, then `git worktree remove`.
- The forge's web pages cannot show, search or review what is locked. They list the branches `cflk/<number>`; rules for branch names have to let them pass, and nobody may tidy them away.
- Who does not want the locked blocks in a clone at all: `git config --add remote.origin.fetch '^refs/heads/cflk/*'`. Then `cflk status` cannot say how many more there are, and this clone does not help when the forge loses something.
- `cflk tidy <folder>` packs everything into one block again. It is needed for two things only: to let go of versions no branch holds any more (the forge deletes the old blocks when it cleans up), and to free this computer's disk of the second copy git-lfs makes of every big file that is added; only copies go that the forge, asked for each, has in the right size. That it still has what it checked on arrival is taken on trust, as with every big file in Git.

## When something breaks off

- The program, git or the whole computer may die at any moment: the same command again goes on from there. When a git that `cflk` had started is still at work, it waits for that one. `cflk` writes new files beside their place, waits until they are on the disk, notes which file goes where, and then swaps each in as a whole, so there is never a half of one. What was being joined when it died is taken back before anything else; what somebody has written since stays.
- Until then git may take some files for deleted. So a folder in that state cannot be saved, `git push` in it is refused, and `cflk git <folder> …` puts it right first.
- Git itself writes files piece by piece. When `git pull`, `git merge` or `git switch` dies in a locked folder, or the power goes at that moment, one of the files may be cut short, as in any repository; look at `cflk git <folder> diff` before you save. `cflk open` and `cflk save` have no such moment.
- Locks that a dead git leaves behind (`index.lock`) are cleared away, unless it died in the very moment before it could say whose it is; then git names the file, and it has to be deleted by hand. The same goes for `config.lock` on a disk that cannot give a file a second name (FAT, some network disks).
- A disk of its own mounted inside a locked folder is not joined into: files cannot be swapped in from one disk to another. `cflk` says so and changes nothing.
- When git calls something in a folder's own repository corrupt, empty or no repository at all (a bad disk, a power cut on one that writes in any order, a command too many in there), or `cflk` says that a `memo.json` is missing, get it anew. Your files stay as they are; only what you had deleted since the last `cflk save` is there again, and commits that were never sent become changes. Delete the two that were put aside only when nothing is missing:

```sh
mv contracts ../contracts.mine
mv .git/cflk/<number> ../contracts.old   # git's message names it; of a further working copy: .git/cflk/worktrees/<name>/<number>
cflk open
rm ../contracts.mine/.git; cp -a ../contracts.mine/. contracts/
cflk save
git --git-dir ../contracts.old/git log --all   # as far as git can still read it: commits and branches that were never sent are only in there
```

## The way back

```sh
cflk unlock contracts
git commit -m "contracts is an ordinary folder again" && git push
```

It saves what is new, joins it with what others did, and fetches the big files. Then the folder lies open: nothing is moved, its files are only noted for the next commit of the repository around it, or of the locked folder that it lies in. With big files in it the repository needs git-lfs (`git lfs install`).

- **Everybody else** says `cflk open` and then `git pull`. The first one hears that it was unlocked and takes the files away, the second one brings them as ordinary ones. That happens only when the ordinary folder is at the forge and all of them are saved: each is read once more and compared before it goes; until then nothing changes there.
- **Who has something in it that is not saved** is told so by every `cflk` command: `cflk unlock contracts` there too, then `git commit` and `git pull`. So git joins both, and what both have changed is for a person to decide, as always.
- Folders locked inside it stay locked.
- Its older versions stay locked at the forge. `cflk git cflk/<number> log` reads them, `cflk git cflk/<number> show <commit>:<file>` prints one, and `git push origin :refs/heads/cflk/<number>` lets the forge forget them, once everybody has gone over.
- A locking that broke off before the forge had anything of it goes back the same way.
- Every computer needs `cflk` 0.3 for this: an older one says that the folder was locked by a newer version, and leaves it alone.

To take `cflk` off a computer altogether, also take the guard out of the settings of each repository, or git refuses every commit there: `git config --remove-section hook.cflk-commit; git config --remove-section hook.cflk-push`.

Not there yet: Windows and macOS.

How it works inside, for whoever changes it: [INSIDE.md](INSIDE.md).

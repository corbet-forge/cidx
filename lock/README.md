# cflk: folder lock

Locks single folders, and single files, inside an ordinary Git repository. Each has a key of its own in a key server (OpenBao or Vault). On the computers of the people who may read it the folder lies open and is worked with as always; the forge, its copies and its backups hold locked blocks and learn neither content nor names.

```sh
cflk lock contracts                 # a folder; or a single file; or a folder inside a locked folder
cflk open                           # on another computer: opens everything this person has the right to
cflk save -m "new draft"            # commit and push, joined with what others did; or git itself: cd contracts && git commit … && git push
cflk status
cflk rule contracts                 # the exact lines for the key server that give somebody the right
```

## In one sentence

A locked folder is a small Git repository of its own whose content reaches the forge only as locked blocks.

| Question | Answer |
|---|---|
| Where is the open repository? | in `.git/cflk/<number>/git` of the repository around it; a `.git` file in the folder points there. So history, merging, blame, branches all work inside |
| What does the repository around it show? | nothing: the folder is on its ignore list on this computer (`.git/info/exclude`), and there is no trace of it in what is committed |
| A folder in a locked folder? | the same thing again, with its own key. Who may open the outer one sees only one more unnamed block |
| What does the forge hold? | one reference `refs/cflk/<number>` for each locked folder, beside the branches of the same repository. An ordinary clone does not fetch it |
| How much bigger is it? | 0.1 to 0.8 % more than the same history in plain Git, measured with real histories of 60 versions; big files 0.025 % |
| What does the key server do? | it wraps and unwraps the small random key of each block. The folder's key never leaves it, the content never goes there |
| And if the key server is lost? | everything is also locked for an emergency key, see below |

## What the forge can still see

The repository's name, how many locked folders there are, how many blocks and big files each has and how large they are, and who pushed when. Not: names of folders or files, commit messages, authors, dates of commits, or whether a file it knows lies in there.

What it can do: refuse, or hold something back. A changed or swapped block does not open. An older state is refused by everybody who has seen a newer one; somebody who opens a folder for the first time cannot know.

## Setting up a computer

`cflk` in the `PATH`, and beside it the same file under the name `git-remote-cflk` (a link). For big files also [git-lfs](https://git-lfs.com). Then, in the environment or with `git config --global` (settings of a repository are never read for this, whoever can change a repository could send the keys elsewhere):

| Environment | git setting | What |
|---|---|---|
| `BAO_ADDR` | `cflk.server` | address of the key server |
| `BAO_TOKEN` | `cflk.tokenCommand` | the token, or a command that prints one; else `~/.vault-token` |
| `BAO_CACERT` | `cflk.ca` | certificate of the key server when the system does not know it |
| `BAO_NAMESPACE` | `cflk.namespace` | the namespace in the key server, if the keys lie in one |
| `CFLK_MOUNT` | `cflk.mount` | the name of the `transit` engine, if it is another |
| | `cflk.emergency` | public emergency key (`age1pq…`, from `age-keygen -pq`), one line for each; without one nothing is locked |

Rights are given in the key server, with the lines `cflk rule` prints: `decrypt` to read, `encrypt` as well to change. Who locks new folders also needs `create` and `update` on `transit/keys/+` and `update` on `transit/encrypt/cflk-*`, because the new key's number is not known before; that opens nothing. Never write a star into a `decrypt` rule, it would open every folder.

Two things follow from how rights work here. Whoever may read a folder and may also push to the repository can change it, whatever the key server says about `encrypt`: they know the keys of the blocks they have read. And whoever may push to the repository can take away a locked folder there, or put one of their own at another place; `cflk status` names the number of each open one. What they cannot do is get at your other files that way: a folder is only opened where nothing else lies, a single locked file brings no neighbours along, and nothing is locked for an emergency key that is not set on your computer.

A right that is taken away opens nothing any more from that moment. What the person has opened before stays with them; nothing can change that.

## The emergency key

Its public half stands in the settings; the secret half belongs on paper or in a safe place away from the forge and the key server. It opens everything that was locked while its public half was set. With this program, on any clone:

```sh
CFLK_EMERGENCY_FILE=/path/to/the/key cflk open
```

Without this program, with `git` and [`age`](https://age-encryption.org) alone:

```sh
git clone --mirror <address> r.git; cd r.git; git for-each-ref refs/cflk        # the locked folders
git cat-file blob refs/cflk/<number>:h | age -d -i KEY                         # the head: "place", "refs", "blocks" in order
git init --bare ../open.git                                                    # then for each block, in the order of the list:
git cat-file blob refs/cflk/<number>:b/<name>.0 | age -d -i KEY | git -C ../open.git index-pack --stdin --fix-thin
git -C ../open.git branch main <the commit that "refs" names>
```

A block of several parts (`.0`, `.1`, …) is put together first. A big file is a Git LFS file: its note under `l/` names the locked form. Files that are not text go that way from 1 MiB on, with all others of their ending.

## How it lies there

The reference points to a commit without parent, author or real date, with `h` (the head), `b/<name>.<part>` (blocks: Git packs, in parts of 48 MiB) and `l/…` (notes for the big files, under a keyed hash). Every one of them is an [age](https://age-encryption.org/v1) file with two locks: the folder's key, bound to exactly this folder and this name, and the emergency key.

A change adds a small block. Blocks grow like the digits of a number: a new one takes in its younger neighbours that are less than twice its size, so there are few blocks however often is saved. The new state names the old blocks again, and only new bytes are sent. A push succeeds only if the reference still stands where it was read; otherwise the other person's change is taken in first.

## Good to know

- **Older versions.** Locking a folder that was committed openly before does not change the past: its old versions stay readable in the repository's history until that history is rewritten. The program says so.
- Checking out such an old version writes its open files over the ones in the locked folder, also over work that is not saved: save first. When git has taken files away with it on the way back, `cflk open` lays them out again. `cflk save` does not take that for deleting: when all files are missing, or one that once lay open in the repository around it, it asks for a clear word (`cflk git <folder> rm --cached <file>`).
- After somebody else has locked a folder that was open before: first `git pull`, then `cflk open`.
- The forge's web pages cannot show, search or review what is locked.
- `cflk tidy <folder>` packs everything into one block again. It is needed for two things only: to let go of versions no branch holds any more (the forge deletes the old blocks when it cleans up), and to free this computer's disk of the second copy git-lfs keeps of every big file; only copies go that the forge, asked for each, has in the right size. That it still has what it checked on arrival is taken on trust, as with every big file in Git. While an archive is being locked, that second copy needs its room.
- A long way may break off: `cflk lock` or `cflk save` again goes on with the big files that are still missing at the forge, `cflk open` with those missing here. A folder that is not open completely cannot be saved.
- When both sides changed a file, `cflk save` stops until somebody has decided and said so with `cflk git <folder> add <file>`, also for films and scans, where git leaves only one of the two.
- Only branches and tags are kept, and only what is on a branch is saved.
- A folder is open in one working copy of a repository; a second `git worktree` does not get it.

Not there yet: moving or renaming a locked folder, giving it a new key, making it an ordinary folder again with one command (by hand: delete its `.git` file and its line in `.git/info/exclude`, then `git add` it), Windows and macOS.

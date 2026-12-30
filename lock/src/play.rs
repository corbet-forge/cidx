//! Plays a big file that is only at the forge, without fetching it as a whole and without writing anything of it to the disk.
//!
//! A locked file consists of small pieces of 64 KiB, each locked by itself and bound to its place in the file (`age` calls that STREAM). So any of them can be
//! opened without the ones before it, and one that was changed, cut off or put elsewhere does not open. A player needs just that: first the list of contents,
//! which may stand at the end, then the film from where it is to begin.
//!
//! Every player can read from a web address, and nothing else is common to all of them. So for the player this program is a small web server on this computer.
//! Towards the forge it asks only for the parts that are wanted (`Range`), a little ahead of the player, and opens them in memory. Git-lfs cannot do that, it
//! fetches whole files; so the forge is asked directly here, in the same words (https://github.com/git-lfs/git-lfs/tree/main/docs/api).

use crate::{
    git::{self, Repo, SECRET},
    keys::KeyServer,
    lfs::{self, At},
    outer::Outer,
    seal,
    store::random_hex,
    unit::shown,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Error, ErrorKind, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// So much is asked of the forge at once. A question costs a journey of a quarter of a second, so not less; and whoever jumps about in a film has fetched the
/// rest of it for nothing, so not much more.
const PIECE: u64 = 2 << 20;
/// So many further ones are on their way while the player reads one.
const AHEAD: u64 = 3;
/// So many are kept in memory: a player goes back and forth between the film and its list of contents.
const KEPT: usize = 24;
/// Some programs only hand the address on to another one and end at once (`xdg-open`, a VLC that is open already). Then this goes on until nobody has asked for
/// so long.
const PATIENCE: Duration = Duration::from_secs(600);

/// So long a part is asked for again and again. Players themselves wait for about a minute.
const STUBBORN: Duration = Duration::from_secs(50);

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The locked form of a file: on a disk, or at the forge.
trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

impl Outer {
    /// `cflk play`: starts a player for this file and waits until it ends. `keys`: only asked for when the file is not here.
    pub fn play(
        &self,
        keys: impl FnOnce() -> Result<Box<dyn KeyServer>>,
        path: &Path,
    ) -> Result<()> {
        let place = self.place_of(path)?;
        let called = shown(&place);
        let there = git::what_lies(path)?;
        let there = there.with_context(|| format!("{called}: nothing lies there"))?;
        ensure!(there.is_file(), "{called} is no file");
        let Some((oid, size)) = lfs::note_at(path) else {
            // it lies here as a whole, and nothing is in the way of a player
            let ended = start(path.as_os_str())?.0.wait().context("the player")?;
            ensure!(ended.success(), "the player: {ended}");
            return Ok(());
        };
        let unit = self.holder(&place)?;
        let unit = unit.with_context(|| format!("{called} is only the note of a big file, and lies in no locked folder; `git lfs pull` fetches it"))?;
        let (name, at) = lfs::locked_form(&unit, &oid)?;
        let from: Box<dyn Source> = match at {
            At::Disk(file) => Box::new(file),
            At::Forge { url, oid, size } => Box::new(Pieces::new(Forge {
                repo: unit.store.repo.clone(),
                url,
                agent: agent()?,
                oid,
                size,
                login: Mutex::default(),
                there: Mutex::default(),
            })),
        };
        let mut open = seal::open(keys()?.as_ref(), &unit.id, &name, from)?;
        // the last piece says that it is the last one: so nothing was cut off
        let long = open.seek(SeekFrom::End(0)).context(called.clone())?;
        ensure!(long == size, "{called}: its note says another size");
        let film = Film {
            // a web page in a browser on this computer could ask here too, but it cannot guess this
            way: format!("/{}/{}", random_hex(16), plain_name(&place)),
            kind: kind_of(&place),
            size,
            open: Mutex::new(open),
            asked: Mutex::default(),
        };
        film.show()
    }
}

/// Starts the player with this file or address. True: the program only hands it on to another one.
fn start(what: &OsStr) -> Result<(Child, bool)> {
    let begin = |c: &mut Command| {
        for name in SECRET {
            c.env_remove(name);
        }
        c.spawn()
    };
    if let Some(own) = git::user_config("cflk.player")? {
        let how = format!("{own} \"$@\"");
        let mut c = Command::new("sh");
        let c = c.args(["-c", &how, "cflk"]).arg(what);
        return Ok((begin(c).context("cflk.player")?, false));
    }
    // the last one opens it in the browser, which plays the usual kinds
    let open = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    for (name, hands_on) in [("mpv", false), ("vlc", false), (open, true)] {
        match begin(Command::new(name).arg(what)) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            r => {
                let player = r.with_context(|| name.to_string())?;
                if hands_on {
                    eprintln!("cflk: neither mpv nor vlc is here, so whatever this computer opens it with plays it; a browser may keep parts of it on the disk");
                }
                return Ok((player, hands_on));
            }
        }
    }
    bail!("no player was found: `git config --global cflk.player <command>` names one")
}

/// A film that is open, for whoever has its address.
struct Film<R> {
    way: String,
    kind: &'static str,
    size: u64,
    /// One for all: when a player asks for two parts at once, one of them waits a moment.
    open: Mutex<R>,
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    /// How many are getting something at this moment.
    now: usize,
    last: Option<Instant>,
}

impl<R: Read + Seek + Send> Film<R> {
    fn show(&self) -> Result<()> {
        // nobody gets to it from outside this computer
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = format!("http://{}{}", door.local_addr()?, self.way);
        let over = Mutex::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                for c in door.incoming() {
                    if *hold(&over) {
                        return;
                    }
                    if let Ok(c) = c {
                        s.spawn(move || self.serve(c));
                    }
                }
            });
            let done = self.until_the_end(&address);
            *hold(&over) = true;
            let _ = TcpStream::connect(door.local_addr()?); // or it would wait at the door for the next one
            done
        })
    }

    fn until_the_end(&self, address: &str) -> Result<()> {
        let began = Instant::now();
        let (mut player, hands_on) = start(address.as_ref())?;
        let ended = player.wait().context("the player")?;
        let played = hold(&self.asked).last.is_some();
        ensure!(
            ended.success() || (played && hands_on),
            "the player: {ended}"
        );
        if played && !hands_on {
            return Ok(()); // somebody has closed it
        }
        if !ended.success() {
            eprintln!("cflk: what should have opened it said {ended}; something has asked for the film all the same");
        }
        eprintln!("cflk: the film can be seen as long as this runs; Ctrl-C ends it");
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let asked = hold(&self.asked);
            if asked.now == 0 && asked.last.unwrap_or(began).elapsed() > PATIENCE {
                return Ok(());
            }
        }
    }

    fn serve(&self, to: TcpStream) {
        {
            let mut asked = hold(&self.asked);
            (asked.now, asked.last) = (asked.now + 1, Some(Instant::now()));
        }
        // an error here only means that the player has hung up: that is how it jumps to another place
        let _ = self.answer(to);
        let mut asked = hold(&self.asked);
        (asked.now, asked.last) = (asked.now - 1, Some(Instant::now()));
    }

    /// One question, one answer; a player opens a new connection for the next one.
    fn answer(&self, mut to: TcpStream) -> std::io::Result<()> {
        // whoever connects and says nothing does not stay for ever
        to.set_read_timeout(Some(Duration::from_secs(20)))?;
        let mut from = BufReader::new(to.try_clone()?.take(64 << 10));
        let (mut first, mut range) = (String::new(), None);
        from.read_line(&mut first)?;
        loop {
            let mut line = String::new();
            from.read_line(&mut line)?;
            match line.trim_end().split_once(':') {
                Some((k, v)) if k.eq_ignore_ascii_case("range") => {
                    range = Some(v.trim().to_string())
                }
                Some(_) => {}
                None => break,
            }
        }
        // a browser would put it into its store on the disk; not everything in one goes by this, so the README names it
        let mut say = |status: &str, more: &str, len: u64| {
            write!(
                to,
                "HTTP/1.1 {status}\r\n{more}Content-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            )
        };
        let mut first = first.split(' ');
        let (what, way) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
        if way != self.way || !matches!(what, "GET" | "HEAD") {
            return say("404 Not Found", "", 0);
        }
        let about = format!("Content-Type: {}\r\nAccept-Ranges: bytes\r\n", self.kind);
        let (mut at, end) = match range.map(|r| part_of(&r, self.size)) {
            None | Some(Part::All) => {
                say("200 OK", &about, self.size)?;
                (0, self.size)
            }
            Some(Part::Of(a, b)) => {
                let which = format!("Content-Range: bytes {a}-{}/{}\r\n", b - 1, self.size);
                say("206 Partial Content", &(about + &which), b - a)?;
                (a, b)
            }
            Some(Part::Outside) => {
                let which = format!("Content-Range: bytes */{}\r\n", self.size);
                return say("416 Range Not Satisfiable", &which, 0);
            }
        };
        let mut buf = vec![0; 64 << 10];
        while what == "GET" && at < end {
            let most = buf.len().min((end - at) as usize);
            if let Err(e) = self.read(at, &mut buf[..most]) {
                // the player only sees that it ends too early
                eprintln!("cflk: {e}");
                break;
            }
            to.write_all(&buf[..most])?;
            at += most as u64;
        }
        Ok(())
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let mut open = hold(&self.open);
        open.seek(SeekFrom::Start(at))?;
        open.read_exact(buf)
    }
}

#[derive(Debug, PartialEq)]
enum Part {
    All,
    /// From here to here, the last one not included.
    Of(u64, u64),
    Outside,
}

/// What a player means by `Range`: `bytes=100-199`, `bytes=100-` or `bytes=-100` (the last hundred). Anything else is answered with all of it, as the rules say.
fn part_of(range: &str, size: u64) -> Part {
    let one = range.strip_prefix("bytes=").filter(|r| !r.contains(','));
    let Some((a, b)) = one.and_then(|r| r.trim().split_once('-')) else {
        return Part::All;
    };
    let (from, to) = match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) if b < a => return Part::All,
        (Ok(a), Ok(b)) => (a, b.saturating_add(1).min(size)),
        (Ok(a), Err(_)) if b.is_empty() => (a, size),
        (Err(_), Ok(last)) if a.is_empty() => (size.saturating_sub(last), size),
        _ => return Part::All,
    };
    if from < to {
        Part::Of(from, to)
    } else {
        Part::Outside
    }
}

/// The name of the file for the title of the player, with only such signs as may stand in an address.
fn plain_name(place: &str) -> String {
    let mut out = String::new();
    for b in place.rsplit('/').next().unwrap_or(place).bytes() {
        match b {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'.' | b'-' | b'_' => out.push(b.into()),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

/// A browser goes by this, or it would only offer to save the file.
fn kind_of(name: &str) -> &'static str {
    let ending = name.rsplit('.').next().unwrap_or("").to_lowercase();
    match ending.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// The locked form at the forge, as if it lay here.
struct Pieces {
    all: Arc<Fetched>,
    at: u64,
}

struct Fetched {
    forge: Forge,
    /// The one that was used last stands at the end.
    kept: Mutex<Vec<(u64, Arc<Piece>)>>,
}

/// A part that is here, or on its way.
#[derive(Default)]
struct Piece {
    come: Mutex<Come>,
    more: Condvar,
}

/// What has come of it, and why no more will come.
type Come = (Vec<u8>, Option<String>);

impl Pieces {
    fn new(forge: Forge) -> Pieces {
        let (last, kept) = (forge.size.saturating_sub(1) / PIECE, Mutex::default());
        let all = Arc::new(Fetched { forge, kept });
        let new = Pieces { all, at: 0 };
        // These two are needed before a player can begin: they may come while the key is on its way.
        new.get(last);
        new.get(0);
        new
    }

    /// The piece with this number. Somebody else may be fetching it already.
    fn get(&self, k: u64) -> Arc<Piece> {
        let mut kept = hold(&self.all.kept);
        let find = |kept: &[(u64, Arc<Piece>)], k| kept.iter().position(|(n, _)| *n == k);
        // Whoever comes from the piece before will want the next ones too. Who only looks somewhere, for the list of contents at the end, will not.
        let on = k > 0 && find(&kept, k - 1).is_some();
        let last = (self.all.forge.size - 1) / PIECE;
        for n in (k..=last.min(k + if on { AHEAD } else { 0 })).rev() {
            let there = find(&kept, n).map(|at| kept.remove(at));
            // One that could not be had is asked for again, but only when it is its turn: this is called for every few bytes that somebody reads.
            let there = there.filter(|(_, p)| n != k || hold(&p.come).1.is_none());
            let piece = there.unwrap_or_else(|| {
                let piece = Arc::<Piece>::default();
                let (all, to) = (self.all.clone(), piece.clone());
                std::thread::spawn(move || all.forge.fetch(n, &to));
                (n, piece)
            });
            kept.push(piece);
        }
        let old = kept.len().saturating_sub(KEPT);
        kept.drain(..old);
        kept[kept.len() - 1].1.clone()
    }
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.all.forge.size || buf.is_empty() {
            return Ok(0);
        }
        let (k, from) = (self.at / PIECE, (self.at % PIECE) as usize);
        let piece = self.get(k);
        let mut come = hold(&piece.come);
        loop {
            if let Some(there) = come.0.get(from..).filter(|t| !t.is_empty()) {
                let n = there.len().min(buf.len());
                buf[..n].copy_from_slice(&there[..n]);
                self.at += n as u64;
                return Ok(n);
            }
            if let Some(why) = &come.1 {
                return Err(Error::other(why.clone()));
            }
            let more = piece.more.wait(come);
            come = more.unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Seek for Pieces {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.all.forge.size.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = to.ok_or(ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// A forge that is asked for one file.
struct Forge {
    /// Whose settings count: for the address, and for the login.
    repo: Repo,
    url: String,
    agent: ureq::Agent,
    oid: String,
    size: u64,
    /// `Basic …`, when it wants one.
    login: Mutex<Option<String>>,
    /// Where the file can be had, as the forge has said. That may hold only for some minutes.
    there: Mutex<Option<Arc<There>>>,
}

struct There {
    href: String,
    header: Vec<(String, String)>,
}

/// To be tried again, or in vain.
enum No {
    Later(anyhow::Error),
    Never(anyhow::Error),
}

const LESS: &str = "the forge has less of it than it said";
const LFS: &str = "application/vnd.git-lfs+json";

fn agent() -> Result<ureq::Agent> {
    // Everything the other side can do, as with git itself: what travels here is locked already. The login is not; but git sends the same one in the same way.
    // Where the forge sends somebody on to another address, the login does not go along; `ureq` sees to that by itself.
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls_graviola::default_provider()));
    Ok(ureq::Agent::config_builder()
        .tls_config(tls.build())
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .user_agent(concat!("cflk/", env!("CARGO_PKG_VERSION")))
        .build()
        .into())
}

impl Forge {
    /// Fetches one piece. A line that breaks, as on a train, is no reason to give up: it goes on from there.
    fn fetch(&self, k: u64, piece: &Piece) {
        let (from, to) = (k * PIECE, self.size.min((k + 1) * PIECE));
        let (since, mut pause) = (Instant::now(), 0);
        let why = loop {
            let have = hold(&piece.come).0.len() as u64;
            match self.part(from + have, to, piece) {
                Ok(()) => return,
                Err(No::Later(_)) if since.elapsed() < STUBBORN => {
                    std::thread::sleep(Duration::from_secs(pause));
                    pause = (2 * pause).clamp(1, 8);
                }
                Err(No::Later(e) | No::Never(e)) => break format!("{e:#}"),
            }
        };
        hold(&piece.come).1 = Some(why);
        piece.more.notify_all();
    }

    fn part(&self, from: u64, to: u64, piece: &Piece) -> Result<(), No> {
        let there = {
            // one asks where it lies, and the others wait for that
            let mut there = hold(&self.there);
            match &*there {
                Some(t) => t.clone(),
                None => there.insert(Arc::new(self.ask()?)).clone(),
            }
        };
        let mut ask = self.agent.get(&there.href);
        for (k, v) in &there.header {
            ask = ask.header(k, v);
        }
        let got = ask
            .header("Range", format!("bytes={from}-{}", to - 1))
            .call();
        let mut got = got.map_err(|e| No::Later(e.into()))?;
        match got.status().as_u16() {
            206 => {}
            // all of it: of use only from the beginning, and then only so far
            200 if from == 0 => {}
            200 => {
                return Err(No::Never(anyhow::anyhow!(
                    "this forge gives a file only as a whole; `cflk open <file>` fetches it"
                )))
            }
            416 => return Err(No::Never(anyhow::anyhow!(LESS))),
            status => {
                // the address may have run out
                hold(&self.there).take_if(|t| Arc::ptr_eq(t, &there));
                return Err(No::Later(anyhow::anyhow!("the forge says {status}")));
            }
        }
        let mut body = got.body_mut().as_reader();
        let mut buf = vec![0; 64 << 10];
        let mut left = (to - from) as usize;
        while left > 0 {
            let most = buf.len().min(left);
            let n = body.read(&mut buf[..most]);
            let n = n.map_err(|e| No::Later(e.into()))?;
            if n == 0 {
                // a line that breaks is an error; this is an answer that is complete, and too short
                return Err(No::Never(anyhow::anyhow!(LESS)));
            }
            left -= n;
            hold(&piece.come).0.extend_from_slice(&buf[..n]);
            piece.more.notify_all();
        }
        Ok(())
    }

    /// Asks where the file can be had, as git-lfs does it before it fetches something.
    fn ask(&self) -> Result<There, No> {
        let what = json!({
            "operation": "download",
            "transfers": ["basic"],
            "hash_algo": "sha256",
            "objects": [{"oid": self.oid, "size": self.size}],
        });
        // first with the login that git knows, if it knows one; and only when the forge wants one, somebody is asked for it
        for somebody in [false, true] {
            let mut login = hold(&self.login);
            if login.is_none() {
                *login = self.login(somebody).map_err(No::Never)?;
            }
            let mut ask = self.agent.post(format!("{}/objects/batch", self.url));
            ask = ask.header("Accept", LFS);
            if let Some(l) = &*login {
                ask = ask.header("Authorization", l);
            }
            let got = ask.content_type(LFS).send(what.to_string());
            let mut got = got.map_err(|e| No::Later(e.into()))?;
            let status = got.status().as_u16();
            let text = got.body_mut().read_to_string().unwrap_or_default();
            let text: Value = serde_json::from_str(&text).unwrap_or_default();
            match status {
                200..=299 => return self.found(&text["objects"][0], login.as_deref()),
                401 if !somebody => *login = None,
                401 | 403 | 404 => {
                    let why = shown(text["message"].as_str().unwrap_or("no right to it"));
                    return Err(No::Never(anyhow::anyhow!("the forge says {status}: {why}")));
                }
                _ => return Err(No::Later(anyhow::anyhow!("the forge says {status}"))),
            }
        }
        Err(No::Never(anyhow::anyhow!(
            "the forge does not accept the login"
        )))
    }

    fn found(&self, one: &Value, login: Option<&str>) -> Result<There, No> {
        let get = &one["actions"]["download"];
        let Some(href) = get["href"].as_str() else {
            let why = one["error"]["message"]
                .as_str()
                .unwrap_or("it does not have it");
            return Err(No::Never(anyhow::anyhow!(
                "the forge does not give this big file: {}",
                shown(why)
            )));
        };
        let all = get["header"].as_object().into_iter().flatten();
        let mut header: Vec<(String, String)> = all
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect();
        // the login only goes to the one it was made for
        let has = header
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        if let (false, Some(l), true) = (has, login, host(href) == host(&self.url)) {
            header.push(("Authorization".into(), l.into()));
        }
        Ok(There {
            href: href.into(),
            header,
        })
    }

    /// The name and password that git has for the forge. `somebody`: git may ask the person.
    fn login(&self, somebody: bool) -> Result<Option<String>> {
        let mut c = self.repo.cmd(["credential", "fill"]);
        if !somebody {
            c.env("GIT_ASKPASS", "true"); // a program that answers every question with nothing
        }
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut to = c.stdin.take().context("no input")?;
        to.write_all(format!("url={}\n\n", self.url).as_bytes())?;
        drop(to);
        let said = c.wait_with_output()?;
        let said = String::from_utf8_lossy(&said.stdout);
        let of = |k: &str| {
            said.lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
        };
        let both = of("username")
            .zip(of("password"))
            .filter(|(_, p)| !p.is_empty());
        Ok(both.map(|(name, pass)| format!("Basic {}", B64.encode(format!("{name}:{pass}")))))
    }
}

/// The part of an address that says who gets the question.
fn host(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..].find('/').map_or(url.len(), |i| start + i);
    &url[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_gets_the_part_it_means() {
        for (range, part) in [
            ("bytes=0-", Part::Of(0, 1000)),
            ("bytes=0-0", Part::Of(0, 1)),
            ("bytes=200-299", Part::Of(200, 300)),
            ("bytes=990-5000", Part::Of(990, 1000)),
            ("bytes=-10", Part::Of(990, 1000)),
            ("bytes=-5000", Part::Of(0, 1000)),
            ("bytes=1000-", Part::Outside),
            ("bytes=-0", Part::Outside),
            ("bytes=5-3", Part::All),
            ("bytes=0-1,5-6", Part::All),
            ("bytes=x-", Part::All),
            ("lines=1-2", Part::All),
        ] {
            assert_eq!(part_of(range, 1000), part, "{range}");
        }
    }

    #[test]
    fn a_login_stays_with_its_forge() {
        let at = "https://forge.example";
        for same in ["https://forge.example/x", "https://forge.example"] {
            assert_eq!(host(same), at);
        }
        for other in [
            "http://forge.example/x",
            "https://forge.example:444/x",
            "https://forge.example.evil/x",
            "https://evil/https://forge.example/x",
        ] {
            assert_ne!(host(other), at, "{other}");
        }
    }

    #[test]
    fn a_name_in_an_address_has_only_plain_signs() {
        assert_eq!(plain_name("a b/Ferien #1.mp4"), "Ferien%20%231.mp4");
    }
}

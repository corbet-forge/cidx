//! A film is played while it is still locked: `cflk play`.

mod world;
use std::{
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Stdio},
    time::{Duration, Instant},
};
use world::{lfs::Lfs, World, *};

/// A film that cannot be packed: every place in it is different.
fn film(size: usize) -> Vec<u8> {
    let mut d = Dice::new(7);
    (0..size).map(|_| d.next(256) as u8).collect()
}

/// A player that is open: it has written down what it was given, and stays until it is closed.
struct Playing {
    cflk: Child,
    address: String,
    stop: PathBuf,
}

impl Playing {
    fn new(p: &Person, file: &str) -> Playing {
        let [at, stop] = ["address", "stop"].map(|n| p.home.join(n));
        let _ = std::fs::remove_file(&at);
        let _ = std::fs::remove_file(&stop);
        let text =
            "printf %s \"$1\" > ~/a; mv ~/a ~/address; until [ -e ~/stop ] || [ ! -e ~/player ]; do sleep 0.02; done";
        std::fs::write(p.home.join("player"), text).unwrap();
        p.run("git", &["config", "--global", "cflk.player", "sh ~/player"]);
        let mut c = p.command("cflk", &["play", file]);
        let cflk = c.stderr(Stdio::piped()).spawn().unwrap();
        let since = Instant::now();
        let mut all = Playing {
            cflk,
            address: String::new(),
            stop,
        };
        while !at.exists() {
            if all.cflk.try_wait().unwrap().is_some() {
                panic!("it ended: {}", all.said());
            }
            assert!(since.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        all.address = std::fs::read_to_string(at).unwrap();
        all
    }

    fn said(&mut self) -> String {
        let mut said = String::new();
        let mut from = self.cflk.stderr.take().unwrap();
        from.read_to_string(&mut said).unwrap();
        said
    }

    /// What a player asks for, and what it gets: the first line, and the content.
    fn ask(&self, what: &str, range: Option<&str>) -> (String, Vec<u8>) {
        let rest = self.address.strip_prefix("http://").unwrap();
        let (host, way) = rest.split_once('/').unwrap();
        self.ask_at(host, &format!("{what} /{way}"), range)
    }

    fn ask_at(&self, host: &str, first: &str, range: Option<&str>) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(host).unwrap();
        let range = range.map_or(String::new(), |r| format!("Range: bytes={r}\r\n"));
        write!(c, "{first} HTTP/1.1\r\nHost: {host}\r\n{range}\r\n").unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(all[..at].to_vec()).unwrap();
        (head, all[at + 4..].to_vec())
    }

    /// Closes the player; the program ends with it.
    fn close(mut self) -> String {
        std::fs::write(&self.stop, "").unwrap();
        let said = self.said();
        assert!(self.cflk.wait().unwrap().success(), "{said}");
        said
    }
}

/// A test that fails must not leave a player behind: whoever waits for the output of the tests would wait for that one too.
impl Drop for Playing {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.stop, "");
        let _ = self.cflk.kill();
        let _ = self.cflk.wait();
    }
}

/// Anna has locked a film; Ben has only its note.
fn two<'a>(w: &'a World, lfs: Option<&Lfs>, name: &str, film: &[u8]) -> [Person<'a>; 2] {
    let (anna, mut ben) = (w.person("anna"), w.person("ben"));
    if let Some(l) = lfs {
        l.of(&anna);
        l.of(&ben);
    }
    anna.begin();
    anna.write(name, film);
    anna.run("cflk", &["lock", "law"]);
    ben.more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    ben.run("cflk", &["open"]);
    assert!(ben.read(name).starts_with("version https://git-lfs"));
    [anna, ben]
}

#[test]
fn a_film_is_played_without_being_fetched() {
    if !lfs_is_here() {
        return;
    }
    let all = film((9 << 20) + 12345);
    for over_the_web in [false, true] {
        let (w, lfs) = (World::new(), over_the_web.then(Lfs::new));
        let name = "law/Ferien #1.mkv";
        let [_, ben] = two(&w, lfs.as_ref(), name, &all);
        let asked = w.keys.lock().unwrap().asked;
        let p = Playing::new(&ben, name);
        assert!(p.address.ends_with("/Ferien%20%231.mkv"), "{}", p.address);
        let size = all.len();
        for (range, from, to) in [
            ("0-", 0, size),
            ("0-99", 0, 100),
            ("5000000-5100000", 5000000, 5100001),
            ("-200", size - 200, size),
            ("9000000-", 9000000, size),
            ("65535-65536", 65535, 65537),
        ] {
            let (head, body) = p.ask("GET", Some(range));
            assert!(head.starts_with("HTTP/1.1 206 "), "{head}");
            let which = format!("Content-Range: bytes {from}-{}/{size}", to - 1);
            assert!(head.contains(&which), "{head}");
            assert!(body == all[from..to], "{range}");
        }
        let (head, body) = p.ask("GET", None);
        assert!(head.starts_with("HTTP/1.1 200 ") && body == all, "{head}");
        for l in [
            "Content-Type: video/x-matroska",
            "Accept-Ranges: bytes",
            "Cache-Control: no-store",
        ] {
            assert!(head.contains(l), "{head}");
        }
        let (head, body) = p.ask("HEAD", None);
        assert!(head.contains(&format!("Content-Length: {size}")) && body.is_empty());
        let (head, _) = p.ask("GET", Some("99999999-"));
        assert!(head.starts_with("HTTP/1.1 416 "), "{head}");
        // who does not have the address gets nothing
        let host = p.address.split('/').nth(2).unwrap().to_string();
        for way in [
            "/",
            "/Ferien%20%231.mkv",
            "/0123456789abcdef/Ferien%20%231.mkv",
        ] {
            let (head, body) = p.ask_at(&host, &format!("GET {way}"), None);
            assert!(
                head.starts_with("HTTP/1.1 404 ") && body.is_empty(),
                "{head}"
            );
        }
        // a player hangs up when it jumps to another place: nothing to speak of
        for _ in 0..3 {
            let mut c = TcpStream::connect(&host).unwrap();
            let way = p.address.split_once(&host).unwrap().1;
            write!(c, "GET {way} HTTP/1.1\r\n\r\n").unwrap();
            c.read_exact(&mut [0; 5000]).unwrap();
        }
        drop(TcpStream::connect(&host).unwrap());
        assert_eq!(p.close(), "");
        // one key for all of that, and nothing of the film on the disk
        assert_eq!(w.keys.lock().unwrap().asked, asked + 1);
        for f in files(&ben.home) {
            let text = std::fs::read(&f).unwrap();
            for part in all.chunks(1 << 20).map(|c| &c[..64]) {
                assert!(!text.windows(64).any(|t| t == part), "{}", f.display());
            }
        }
        assert!(ben.read(name).starts_with("version https://git-lfs"));
    }
}

/// Whoever looks at the beginning, the middle and the end of a film does not fetch the rest of it.
#[test]
fn only_what_is_played_travels() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, all) = (World::new(), Lfs::new(), film(52 << 20));
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let lines = {
        let mut kept = lfs.kept.lock().unwrap();
        kept.given.clear();
        kept.lines
    };
    let p = Playing::new(&ben, "law/film.mp4");
    let look = |from: usize| {
        let (_, body) = p.ask("GET", Some(&format!("{from}-{}", from + 99_999)));
        assert!(body == all[from..from + 100_000]);
    };
    let sent = || {
        let kept = lfs.kept.lock().unwrap();
        kept.given.iter().map(|(a, b)| b - a).sum::<usize>()
    };
    let places = [0, all.len() - 100_000, 20 << 20];
    places.iter().for_each(|at| look(*at));
    let some = sent();
    assert!(some <= 8 << 20, "{some}");
    // the same places once more: they are still here
    places.iter().for_each(|at| look(*at));
    assert_eq!(sent(), some);
    // who goes on from there finds the next pieces on their way, but not the rest of the film
    look(22 << 20);
    let since = Instant::now();
    while sent() - some <= 4 << 20 {
        assert!(since.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    let ahead = sent() - some;
    assert!(ahead <= 8 << 20, "{ahead}");
    // from the beginning to the end: each piece once, and not each over a connection of its own, for a new one takes long
    assert!(p.ask("GET", None).1 == all);
    let whole = sent();
    assert!(whole < all.len() + (3 << 20), "{whole}");
    let lines = lfs.kept.lock().unwrap().lines - lines;
    assert!(lines <= 14, "{lines}");
    // it does not keep the whole film in memory
    look(0);
    assert!(sent() > whole);
    p.close();
    // the forge loses the rest while somebody is watching: it is not asked for that with every few bytes that the player reads
    let p = Playing::new(&ben, "law/film.mp4");
    {
        let mut kept = lfs.kept.lock().unwrap();
        kept.logins.clear();
        kept.files.values_mut().for_each(|f| f.truncate(8 << 20));
    }
    let (_, body) = p.ask("GET", None);
    let len = body.len();
    assert!(
        len > 7 << 20 && len < 8 << 20 && body == all[..len],
        "{len}"
    );
    let asked = lfs.kept.lock().unwrap().logins.len();
    assert!(asked <= 12, "{asked}");
    p.close();
}

/// On a train: the line breaks again and again, and an address that the forge has given holds only for a while.
#[test]
fn a_line_that_breaks_does_not_stop_the_film() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, all) = (World::new(), Lfs::new(), film((7 << 20) + 1));
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let asked = {
        let mut kept = lfs.kept.lock().unwrap();
        (kept.breaks, kept.holds) = (3, Some(5));
        kept.asked
    };
    let p = Playing::new(&ben, "law/film.mp4");
    assert!(p.ask("GET", None).1 == all);
    let kept = lfs.kept.lock().unwrap();
    assert_eq!((kept.breaks, kept.holds), (0, None));
    assert_eq!(kept.asked, asked + 2);
    drop(kept);
    p.close();
    // a bad moment of the forge itself: what went wrong once is not kept
    let p = Playing::new(&ben, "law/film.mp4");
    lfs.kept.lock().unwrap().whole = true;
    let (_, body) = p.ask("GET", None);
    assert!(body == all[..body.len()] && body.len() < all.len());
    lfs.kept.lock().unwrap().whole = false;
    assert!(p.ask("GET", None).1 == all);
    let said = p.close();
    assert_eq!(said.matches("only as a whole").count(), 1, "{said}");
}

/// The login for the forge goes to the forge, and not to a place that it only names.
#[test]
fn a_login_goes_to_nobody_else() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, other) = (World::new(), Lfs::new(), Lfs::new());
    let all = film(3 << 20);
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let play = || {
        let p = Playing::new(&ben, "law/film.mp4");
        assert!(p.ask("GET", None).1 == all);
        p.close();
    };
    // the forge does not say again what it has been told already
    lfs.kept.lock().unwrap().bare = true;
    play();
    let kept = lfs.kept.lock().unwrap();
    assert!(!kept.logins.is_empty() && kept.logins.iter().all(Option::is_some));
    let mut there = other.kept.lock().unwrap();
    (there.open, there.files) = (true, kept.files.clone());
    drop((kept, there));
    // it names another place, or sends everybody on to it
    for sends_on in [false, true] {
        let mut kept = lfs.kept.lock().unwrap();
        let place = Some(other.url.clone());
        (kept.elsewhere, kept.sends_on) = if sends_on {
            (None, place)
        } else {
            (place, None)
        };
        drop(kept);
        play();
        let mut there = other.kept.lock().unwrap();
        assert!(!there.logins.is_empty() && there.logins.iter().all(Option::is_none));
        there.logins.clear();
    }
}

/// Git asks the person for a login only when nobody else knows it and the forge wants one.
#[test]
fn somebody_is_asked_for_a_login_only_when_it_is_needed() {
    if !lfs_is_here() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let (w, lfs, all) = (World::new(), Lfs::new(), film(3 << 20));
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let (ask, asked) = (ben.home.join("ask"), ben.home.join("asked"));
    let text = "#!/bin/sh\necho x >> ~/asked\ncase \"$1\" in User*) echo anybody;; *) echo secret;; esac\n";
    std::fs::write(&ask, text).unwrap();
    std::fs::set_permissions(&ask, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ask = ask.display().to_string();
    ben.run("git", &["config", "--global", "core.askPass", &ask]);
    let play = || {
        let p = Playing::new(&ben, "law/film.mp4");
        assert!(p.ask("GET", None).1 == all);
        p.close();
    };
    play();
    assert!(!asked.exists());
    ben.run(
        "git",
        &["config", "--global", "--unset", "credential.helper"],
    );
    play();
    assert_eq!(std::fs::read_to_string(&asked).unwrap(), "x\nx\n");
    // a forge that is open to everybody
    let _ = std::fs::remove_file(&asked);
    lfs.kept.lock().unwrap().open = true;
    play();
    assert!(!asked.exists());
}

/// `xdg-open` and an open VLC only hand the address on; the film goes on without them. One that could not begin ends it.
#[test]
fn a_player_that_hands_the_address_on() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, all) = (World::new(), Lfs::new(), film(3 << 20));
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let p = Playing::new(&ben, "law/film.mp4");
    std::fs::write(&p.stop, "").unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert!(p.ask("GET", None).1 == all);
    drop(p);
    ben.run(
        "git",
        &["config", "--global", "cflk.player", "no-such-player"],
    );
    let said = ben.fails("cflk", &["play", "law/film.mp4"]);
    assert!(said.contains("the player: exit status: 127"), "{said}");
}

#[test]
fn a_changed_film_stops_where_it_was_changed() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, all) = (World::new(), Lfs::new(), film(5 << 20));
    let [_, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let whole = lfs.kept.lock().unwrap().files.clone();
    let change = |how: &dyn Fn(&mut Vec<u8>)| {
        let mut files = whole.clone();
        files.values_mut().for_each(how);
        lfs.kept.lock().unwrap().files = files;
    };
    change(&|f| f[3 << 20] ^= 1);
    let p = Playing::new(&ben, "law/film.mp4");
    let (_, body) = p.ask("GET", None);
    let len = body.len();
    assert!(
        len > 2 << 20 && len <= 3 << 20 && body == all[..len],
        "{len}"
    );
    // what lies behind that place is as it was
    let (_, body) = p.ask("GET", Some("4000000-"));
    assert!(body == all[4000000..]);
    p.close();
    // one that was cut off does not even begin, wherever that was
    for size in [4 << 20, 3 << 20, 100] {
        change(&|f| f.truncate(size));
        let said = ben.fails("cflk", &["play", "law/film.mp4"]);
        let less = "the forge has less of it than it said";
        assert!(said.contains(less), "{size}: {said}");
    }
}

#[test]
fn what_stands_in_the_way_is_said() {
    if !lfs_is_here() {
        return;
    }
    let (w, lfs, all) = (World::new(), Lfs::new(), film(3 << 20));
    let [anna, ben] = two(&w, Some(&lfs), "law/film.mp4", &all);
    let play = |p: &Person, why: &str| {
        let said = p.fails("cflk", &["play", "law/film.mp4"]);
        assert!(said.contains(why), "{said}");
    };
    ben.run("git", &["config", "--global", "cflk.player", "true"]);
    // a forge that cannot do it
    lfs.kept.lock().unwrap().whole = true;
    play(&ben, "only as a whole");
    lfs.kept.lock().unwrap().whole = false;
    // a wrong login
    let helper = |pass: &str| format!("!f() {{ echo username=anybody; echo password={pass}; }}; f");
    ben.run(
        "git",
        &["config", "--global", "credential.helper", &helper("no")],
    );
    play(&ben, "the forge says 401: who are you");
    ben.run(
        "git",
        &["config", "--global", "credential.helper", &helper("secret")],
    );
    // no right to the folder any more
    let key = format!("cflk-{}", ben.id("law"));
    let right = |on: bool| {
        let who = ("ben".to_string(), key.clone());
        let mut k = w.keys.lock().unwrap();
        if on {
            k.refused.remove(&who)
        } else {
            k.refused.insert(who)
        }
    };
    right(false);
    play(&ben, "no right to decrypt");
    right(true);
    // the forge has lost it
    lfs.kept.lock().unwrap().files.clear();
    play(&ben, "the forge does not give this big file: gone");
    // where the whole film lies the player gets just that, and nobody is asked for a key
    w.keys.lock().unwrap().off = true;
    let p = Playing::new(&anna, "law/film.mp4");
    let there = anna.repo.join("law/film.mp4").canonicalize().unwrap();
    assert_eq!(PathBuf::from(&p.address), there);
    p.close();
}

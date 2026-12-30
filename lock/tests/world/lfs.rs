//! A place for big files that is asked over the web, as Forgejo and the others have it: with a login, and with addresses that hold only for some time.

use super::Person;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct Kept {
    pub files: HashMap<String, Vec<u8>>,
    /// Which parts were given away: from, to.
    pub given: Vec<(usize, usize)>,
    /// How often somebody asked where a file is.
    pub asked: usize,
    /// The next so many answers break off in the middle.
    pub breaks: usize,
    /// After so many answers an address holds no longer.
    pub holds: Option<usize>,
    /// It gives a file only as a whole.
    pub whole: bool,
    /// It says where a file is, and leaves it to the one who asks to log in there.
    pub bare: bool,
    /// The files lie at this other address.
    pub elsewhere: Option<String>,
    /// It sends everybody who comes for a file on to this other address.
    pub sends_on: Option<String>,
    /// Nobody has to log in.
    pub open: bool,
    /// With what somebody came for a file.
    pub logins: Vec<Option<String>>,
    /// How many connections there were.
    pub lines: usize,
    /// So many more files find room.
    pub room: Option<usize>,
}

pub struct Lfs {
    pub url: String,
    pub kept: Arc<Mutex<Kept>>,
}

const LOGIN: &str = "anybody:secret";

impl Lfs {
    pub fn new() -> Lfs {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let kept = Arc::<Mutex<Kept>>::default();
        let (at, all) = (url.clone(), kept.clone());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let (at, all) = (at.clone(), all.clone());
                all.lock().unwrap().lines += 1;
                std::thread::spawn(move || while serve(&c, &at, &all).is_some() {});
            }
        });
        Lfs { url, kept }
    }

    /// From now on the big files of this person's repository lie here.
    pub fn of(&self, p: &Person) {
        p.run("git", &["config", "remote.origin.lfsurl", &self.url]);
        let (name, pass) = LOGIN.split_once(':').unwrap();
        let helper = format!("!f() {{ echo username={name}; echo password={pass}; }}; f");
        p.run("git", &["config", "--global", "credential.helper", &helper]);
        // what this one refuses it refuses again, and eight times is half a minute
        p.run(
            "git",
            &["config", "--global", "lfs.transfer.maxretries", "1"],
        );
    }
}

/// One question and its answer. None: the connection is over.
fn serve(c: &TcpStream, at: &str, all: &Mutex<Kept>) -> Option<()> {
    let mut from = BufReader::new(c);
    let mut first = String::new();
    from.read_line(&mut first).ok().filter(|n| *n > 0)?;
    let mut said = HashMap::new();
    loop {
        let mut l = String::new();
        from.read_line(&mut l).ok()?;
        let Some((k, v)) = l.trim_end().split_once(": ") else {
            break;
        };
        said.insert(k.to_ascii_lowercase(), v.to_string());
    }
    let size = said.get("content-length").map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; size];
    from.read_exact(&mut body).ok()?;
    let answer = |status: &str, more: &str, body: &[u8]| {
        let mut to = c;
        let len = body.len();
        let head = format!("HTTP/1.1 {status}\r\n{more}Content-Length: {len}\r\n\r\n");
        to.write_all(head.as_bytes()).ok()?;
        to.write_all(body).ok()
    };
    let login = format!("Basic {}", B64.encode(LOGIN));
    let mut all = all.lock().unwrap();
    if !all.open && said.get("authorization") != Some(&login) {
        let who = "LFS-Authenticate: Basic realm=\"x\"\r\n";
        let why = json!({"message": "who are you"}).to_string();
        return answer("401 Unauthorized", who, why.as_bytes());
    }
    let mut w = first.split(' ');
    let (what, way) = (w.next().unwrap(), w.next().unwrap());
    match what {
        "POST" => {
            all.asked += 1;
            let v: Value = serde_json::from_slice(&body).unwrap();
            let load = v["operation"].as_str().unwrap();
            let one = |o: &Value| {
                let oid = o["oid"].as_str().unwrap();
                let there = all.files.contains_key(oid);
                let base = all.elsewhere.as_deref().unwrap_or(at);
                let mut get = json!({"href": format!("{base}/{}/{oid}", all.asked)});
                if !all.bare {
                    get["header"] = json!({"Authorization": login, "X-Ticket": "7"});
                }
                match (load, there) {
                    ("download", false) => {
                        json!({"oid": oid, "size": o["size"], "error": {"code": 404, "message": "gone"}})
                    }
                    ("upload", true) => json!({"oid": oid, "size": o["size"]}),
                    _ => json!({"oid": oid, "size": o["size"], "actions": {load: get}}),
                }
            };
            let some: Vec<Value> = v["objects"].as_array().unwrap().iter().map(one).collect();
            let said = json!({"transfer": "basic", "objects": some}).to_string();
            let kind = "Content-Type: application/vnd.git-lfs+json\r\n";
            answer("200 OK", kind, said.as_bytes())
        }
        "PUT" if all.room == Some(0) => answer("413 Content Too Large", "", b""),
        "PUT" => {
            all.room = all.room.map(|n| n - 1);
            let oid = way.rsplit('/').next().unwrap().to_string();
            all.files.insert(oid, body);
            answer("200 OK", "", b"")
        }
        _ => {
            all.logins.push(said.get("authorization").cloned());
            if !all.open && !all.bare && !said.contains_key("x-ticket") {
                return answer("400 Bad Request", "", b"");
            }
            if let Some(other) = &all.sends_on {
                let there = format!("Location: {other}{way}\r\n");
                return answer("302 Found", &there, b"");
            }
            let mut parts = way.rsplit('/');
            let (oid, address) = (parts.next().unwrap(), parts.next().unwrap());
            if all.holds == Some(0) && address == all.asked.to_string() {
                all.holds = None;
                return answer("403 Forbidden", "", b"");
            }
            all.holds = all.holds.map(|n| n.saturating_sub(1));
            let file = all.files.get(oid).unwrap().clone();
            let range = said.get("range").filter(|_| !all.whole);
            let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")) else {
                all.given.push((0, file.len()));
                return answer("200 OK", "", &file);
            };
            let (a, b) = r.split_once('-').unwrap();
            let a: usize = a.parse().unwrap();
            if a >= file.len() {
                return answer("416 Range Not Satisfiable", "", b"");
            }
            let b = b
                .parse()
                .map_or(file.len(), |b: usize| file.len().min(b + 1));
            all.given.push((a, b));
            let which = format!("Content-Range: bytes {a}-{}/{}\r\n", b - 1, file.len());
            if all.breaks > 0 {
                all.breaks -= 1;
                let len = b - a;
                let head = format!("HTTP/1.1 206 X\r\n{which}Content-Length: {len}\r\n\r\n");
                let mut to = c;
                to.write_all(head.as_bytes()).ok()?;
                to.write_all(&file[a..a + len / 3]).ok()?;
                return None;
            }
            answer("206 Partial Content", &which, &file[a..b])
        }
    }
}

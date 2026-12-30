//! Locks single folders and files inside a Git repository, each with a key of its own. See README.md.

pub mod copies;
pub mod ending;
pub mod exchange;
pub mod git;
pub mod guard;
pub mod helper;
pub mod join;
pub mod keys;
pub mod lfs;
pub mod memo;
pub mod moving;
pub mod older;
pub mod outer;
pub mod pack;
pub mod place;
pub mod play;
pub mod rekey;
pub mod seal;
pub mod store;
pub mod sync;
pub mod taken;
pub mod unit;

use std::sync::atomic::{AtomicUsize, Ordering};

/// Does something for each of these, several at a time, and gives the answers in the same order. Most of the time is spent waiting for git, for the disk
/// or for the key server, so ten folders take little longer than one; and one core alone locks only about 0.9 GB in a second.
pub fn side_by_side<T: Sync, R: Send>(all: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if all.len() < 2 {
        return all.iter().map(f).collect();
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let work = || {
            let mut mine = Vec::new();
            loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                match all.get(k) {
                    Some(t) => mine.push((k, f(t))),
                    None => return mine,
                }
            }
        };
        let threads: Vec<_> = (0..cores.min(8).min(all.len()))
            .map(|_| s.spawn(work))
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    out.sort_by_key(|(k, _)| *k);
    out.into_iter().map(|(_, r)| r).collect()
}

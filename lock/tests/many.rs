//! An archive has very many files, as mails do. What a command costs may grow with their number, but not with its square: a list that is compared with itself takes
//! 64 times as long for eight times as many files. It counts the processor time of everything that is started, so it is alone in this program.
mod world;
use world::{Person, World};

/// Processor time of all children that have ended, in seconds.
fn used() -> f64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap();
    let f: Vec<&str> = s.rsplit_once(") ").unwrap().1.split(' ').collect();
    (f[13].parse::<f64>().unwrap() + f[14].parse::<f64>().unwrap()) / 100.0
}

fn mails(p: &Person, how_many: usize, text: &str) {
    for n in 0..how_many {
        p.write(&format!("mail/{}/{n}.eml", n % 90), format!("{n}{text}\n"));
    }
}

fn cost(p: &Person, args: &[&str]) -> f64 {
    let before = used();
    p.run("cflk", args);
    used() - before
}

#[test]
fn eight_times_the_files_do_not_take_much_more_than_eight_times() {
    let first = |files| {
        let w = World::new();
        let anna = w.person("anna");
        anna.begin();
        mails(&anna, files, "");
        cost(&anna, &["lock", "mail"])
    };
    let later = |files| {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        anna.begin();
        mails(&anna, files, "");
        anna.run("cflk", &["lock", "mail"]);
        let mut all = vec![("open for the first time", cost(&ben, &["open"]))];
        mails(&anna, files, ", read");
        all.push(("save, all changed", cost(&anna, &["save"])));
        all.push(("open, all changed", cost(&ben, &["open"])));
        anna.write("mail/.gitattributes", "*.eml -text\n");
        all.push(("save with other rules", cost(&anna, &["save"])));
        all.push(("status", cost(&anna, &["status"])));
        all
    };
    // with fewer the comparing of names does not show beside the rest
    let mut all = vec![("lock", first(3000), first(24_000))];
    let few = later(1000).into_iter().zip(later(8000));
    all.extend(few.map(|((what, few), (_, many))| (what, few, many)));
    for (what, few, many) in all {
        eprintln!("{what}: {few:.2} s, eight times as many: {many:.2} s");
        assert!(many < 10.0 * few.max(0.05), "{what}: {few} s, {many} s");
    }
}

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};
use nimt_diff::anchor::{Edit, NodeId};
use nimt_store::{FileDiff, FileStatus, Hash, HistoryOptions, MergeOutcome, Repo};
use std::collections::HashMap;

pub fn command() -> Command {
    Command::new("vcs")
        .about("Version control: init, commit, log, status, cat, diff, blame, history, bookmark, checkout, merge, export")
        .subcommand_required(true)
        .subcommand(Command::new("init").about("Create an empty nimt repository in the current directory"))
        .subcommand(
            Command::new("commit")
                .about("Record the working copy as a new change")
                .arg(Arg::new("message").short('m').long("message").required(true).help("Commit message"))
                .arg(Arg::new("author").long("author").help("Author name (default: $NIMT_AUTHOR or \"unknown\")")),
        )
        .subcommand(Command::new("log").about("Show changes, newest first"))
        .subcommand(
            Command::new("gc").about("Repack all objects into one pack file").arg(
                Arg::new("prune")
                    .long("prune")
                    .action(clap::ArgAction::SetTrue)
                    .help("Drop objects not reachable from HEAD, bookmarks or the git import/export maps"),
            ),
        )
        .subcommand(Command::new("stats").about("Show store size by object kind and the last import's commit times"))
        .subcommand(Command::new("status").about("Show changed files and unresolved conflicts in the working copy"))
        .subcommand(
            Command::new("diff")
                .about("Show structural changes between revisions (default: HEAD vs working copy)")
                .arg(Arg::new("from").help("Old revision (default: HEAD)"))
                .arg(Arg::new("to").help("New revision (default: working copy)")),
        )
        .subcommand(
            Command::new("blame")
                .about("Show the change that last touched each line, per statement/declaration")
                .arg(Arg::new("path").required(true).help("File path relative to the current directory"))
                .arg(Arg::new("rev").long("rev").help("Revision (default: HEAD)"))
                .arg(
                    Arg::new("ignore-format")
                        .long("ignore-format")
                        .action(clap::ArgAction::SetTrue)
                        .help("Skip whitespace/comment-only changes"),
                ),
        )
        .subcommand(
            Command::new("history")
                .about("Show the changes to one declaration or statement, including everything inside it")
                .arg(Arg::new("path").required(true).help("File path relative to the current directory"))
                .arg(Arg::new("symbol").required(true).help("Dotted name (Foo.bar) or :LINE"))
                .arg(Arg::new("rev").long("rev").help("Revision (default: HEAD)"))
                .arg(
                    Arg::new("ignore-format")
                        .long("ignore-format")
                        .action(clap::ArgAction::SetTrue)
                        .help("Skip whitespace/comment-only changes"),
                ),
        )
        .subcommand(
            Command::new("bookmark")
                .about("List bookmarks, or create/move/delete one")
                .arg(Arg::new("name").help("Bookmark name (omit to list)"))
                .arg(Arg::new("rev").long("rev").help("Revision to point at (default: HEAD)"))
                .arg(
                    Arg::new("delete")
                        .short('d')
                        .long("delete")
                        .action(clap::ArgAction::SetTrue)
                        .requires("name")
                        .help("Delete the bookmark"),
                ),
        )
        .subcommand(
            Command::new("checkout")
                .about("Replace the working copy with a revision; a bookmark becomes the active one")
                .arg(Arg::new("rev").required(true).help("Revision or bookmark")),
        )
        .subcommand(
            Command::new("merge")
                .about("Merge a revision into HEAD (three-way, per anchor and token)")
                .arg(Arg::new("rev").required(true).help("Revision or bookmark to merge"))
                .arg(Arg::new("message").short('m').long("message").help("Merge message (default: \"Merge <rev>\")"))
                .arg(Arg::new("author").long("author").help("Author name (default: $NIMT_AUTHOR or \"unknown\")")),
        )
        .subcommand(
            Command::new("import")
                .about("Replay a git repository's history into changes; branches become bookmarks")
                .arg(Arg::new("git-dir").required(true).help("Source git repository"))
                .arg(
                    Arg::new("branch")
                        .long("branch")
                        .short('b')
                        .action(clap::ArgAction::Append)
                        .help("Branch to import (repeatable; default: the source's current branch)"),
                )
                .arg(
                    Arg::new("max-count")
                        .long("max-count")
                        .short('n')
                        .value_parser(clap::value_parser!(usize))
                        .help("Import only the oldest N commits"),
                ),
        )
        .subcommand(
            Command::new("export")
                .about("Write changes to a git repository as commits (conflicts as markers); bookmarks become branches")
                .arg(Arg::new("git-dir").required(true).help("Target git repository (created bare if missing)"))
                .arg(
                    Arg::new("bookmark")
                        .long("bookmark")
                        .short('b')
                        .action(clap::ArgAction::Append)
                        .help("Bookmark to export (repeatable; default: all, or HEAD as main)"),
                ),
        )
        .subcommand(
            Command::new("cat")
                .about("Print a file as of a revision")
                .arg(Arg::new("path").required(true).help("File path relative to the current directory"))
                .arg(Arg::new("rev").long("rev").help("Revision (default: HEAD)")),
        )
}

pub fn run(m: &ArgMatches) -> Result<()> {
    let cwd = std::env::current_dir()?;
    match m.subcommand() {
        Some(("init", _)) => {
            let repo = Repo::init(&cwd)?;
            println!("Initialized empty nimt repository in {}", repo.root().join(".nimt").display());
        }
        Some(("commit", sub)) => {
            let repo = Repo::open(&cwd)?;
            let msg = sub.get_one::<String>("message").unwrap();
            let h = repo.commit(msg, &author(sub))?;
            println!("[{}] {}", h.short(), first_line(msg));
        }
        Some(("log", _)) => {
            let repo = Repo::open(&cwd)?;
            let mut marks: HashMap<Hash, Vec<String>> = HashMap::new();
            for (name, h) in repo.bookmarks()? {
                marks.entry(h).or_default().push(name);
            }
            for (h, c) in repo.log()? {
                let mut deco = String::new();
                if let Some(names) = marks.get(&h) {
                    deco.push_str(&format!(" [{}]", names.join(", ")));
                }
                if c.parents.len() > 1 {
                    let others: Vec<String> = c.parents[1..].iter().map(|p| p.short()).collect();
                    deco.push_str(&format!(" (merge {})", others.join(" ")));
                }
                println!("{}{deco} {} {}", h.short(), c.author, first_line(&c.message));
            }
        }
        Some(("stats", _)) => {
            let repo = Repo::open(&cwd)?;
            let st = repo.stats()?;
            let mb = |b: u64| b as f64 / 1_048_576.0;
            println!("changes: {}", st.changes);
            println!(
                "store: {} loose ({:.1} MiB), {} packed in {} pack(s) ({:.1} MiB)",
                st.store.loose_objects,
                mb(st.store.loose_bytes),
                st.store.packed_objects,
                st.store.packs,
                mb(st.store.pack_bytes)
            );
            println!("{:<20} {:>9} {:>12} {:>12}", "kind", "objects", "stored MiB", "raw MiB");
            for (k, b) in &st.kinds {
                println!("{k:<20} {:>9} {:>12.1} {:>12.1}", b.objects, mb(b.stored), mb(b.raw));
            }
            if let Ok(t) = std::fs::read_to_string(repo.root().join(".nimt/import-timings")) {
                let mut v: Vec<u64> = t.lines().filter_map(|l| l.parse().ok()).collect();
                v.sort_unstable();
                if !v.is_empty() {
                    let at = |p: f64| v[((v.len() - 1) as f64 * p) as usize] as f64 / 1000.0;
                    println!("last import: {} commits, median {:.1} ms, p95 {:.1} ms, max {:.1} ms", v.len(), at(0.5), at(0.95), at(1.0));
                }
            }
        }
        Some(("gc", sub)) => {
            let repo = Repo::open(&cwd)?;
            let n = if sub.get_flag("prune") {
                let (kept, dropped) = repo.gc_prune()?;
                println!("Dropped {dropped} unreachable object(s)");
                kept
            } else {
                repo.store().gc()?
            };
            let st = repo.store().stats()?;
            println!("Packed {n} object(s) into {} pack(s), {} bytes", st.packs, st.pack_bytes);
        }
        Some(("status", _)) => {
            let repo = Repo::open(&cwd)?;
            match repo.active_bookmark()? {
                Some(b) => println!("On bookmark {b}"),
                None => println!("No active bookmark"),
            }
            let Some(head) = repo.head()? else {
                println!("No changes yet");
                return Ok(());
            };
            let diffs = repo.diff(&head, None)?;
            let conflicts = repo.conflicts(&head)?;
            let changed: std::collections::HashSet<&str> = diffs.iter().map(|d| d.path.as_str()).collect();
            if diffs.is_empty() && conflicts.is_empty() {
                println!("Working copy clean");
            }
            for d in &diffs {
                let c = conflicts.iter().any(|(p, _)| *p == d.path);
                let note = if c { " (was conflicted; commit to resolve)" } else { "" };
                println!("{} {}{note}", status_char(d.status), d.path);
            }
            for (path, cs) in &conflicts {
                if !changed.contains(path.as_str()) {
                    let n = cs.len();
                    println!("C {path} ({n} conflict{})", if n == 1 { "" } else { "s" });
                }
            }
        }
        Some(("bookmark", sub)) => {
            let repo = Repo::open(&cwd)?;
            match sub.get_one::<String>("name") {
                None => {
                    let active = repo.active_bookmark()?;
                    for (name, h) in repo.bookmarks()? {
                        let mark = if active.as_deref() == Some(name.as_str()) { '*' } else { ' ' };
                        println!("{mark} {name} {}", h.short());
                    }
                }
                Some(name) if sub.get_flag("delete") => {
                    repo.delete_bookmark(name)?;
                    println!("Deleted bookmark {name}");
                }
                Some(name) => {
                    let rev = repo.resolve(sub.get_one::<String>("rev").map(String::as_str).unwrap_or("HEAD"))?;
                    repo.set_bookmark(name, &rev)?;
                    println!("{name} -> {}", rev.short());
                }
            }
        }
        Some(("checkout", sub)) => {
            let repo = Repo::open(&cwd)?;
            let rev = sub.get_one::<String>("rev").unwrap();
            let h = repo.checkout(rev)?;
            let msg = repo.change(&h)?.message;
            println!("Now at {} {}", h.short(), first_line(&msg));
        }
        Some(("merge", sub)) => {
            let repo = Repo::open(&cwd)?;
            let rev = sub.get_one::<String>("rev").unwrap();
            let theirs = repo.resolve(rev)?;
            let msg = sub.get_one::<String>("message").cloned().unwrap_or_else(|| format!("Merge {rev}"));
            match repo.merge(&theirs, &msg, &author(sub))? {
                MergeOutcome::UpToDate => println!("Already up to date"),
                MergeOutcome::FastForward(h) => println!("Fast-forward to {}", h.short()),
                MergeOutcome::Merged { change, conflicts } => {
                    println!("[{}] {}", change.short(), first_line(&msg));
                    if !conflicts.is_empty() {
                        println!("Conflicts (resolve them in the working copy, then commit):");
                        for c in conflicts {
                            println!("  {c}");
                        }
                    }
                }
            }
        }
        Some(("diff", sub)) => {
            let repo = Repo::open(&cwd)?;
            let from_name = sub.get_one::<String>("from").map(String::as_str).unwrap_or("HEAD");
            let from = repo.resolve(from_name)?;
            let to = sub.get_one::<String>("to").map(|r| repo.resolve(r)).transpose()?;
            let mut out = std::io::stdout().lock();
            for fd in repo.diff(&from, to.as_ref())? {
                write_file_diff(&mut out, &fd)?;
            }
            out.flush()?;
        }
        Some(("blame", sub)) => {
            let repo = Repo::open(&cwd)?;
            let path = sub.get_one::<String>("path").unwrap();
            let rev = repo.resolve(sub.get_one::<String>("rev").map(String::as_str).unwrap_or("HEAD"))?;
            let rel = repo.rel_path(Path::new(path))?;
            let opts = HistoryOptions { ignore_format: sub.get_flag("ignore-format") };
            let blame = repo.blame(&rev, &rel, opts)?;
            let bytes = repo.read_file(Some(rev), &rel)?.unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let mut authors: HashMap<Hash, String> = HashMap::new();
            for b in &blame {
                if let Some(h) = b.change {
                    if let std::collections::hash_map::Entry::Vacant(e) = authors.entry(h) {
                        e.insert(repo.change(&h)?.author);
                    }
                }
            }
            let width = authors.values().map(|a| a.chars().count()).max().unwrap_or(0);
            let mut out = std::io::stdout().lock();
            for (line, b) in text.lines().zip(&blame) {
                match b.change {
                    Some(h) => writeln!(out, "{} {:<width$} │ {line}", h.short(), authors[&h])?,
                    None => writeln!(out, "{} {:<width$} │ {line}", "-".repeat(12), "")?,
                }
            }
            out.flush()?;
        }
        Some(("history", sub)) => {
            let repo = Repo::open(&cwd)?;
            let path = sub.get_one::<String>("path").unwrap();
            let symbol = sub.get_one::<String>("symbol").unwrap();
            let rev = repo.resolve(sub.get_one::<String>("rev").map(String::as_str).unwrap_or("HEAD"))?;
            let rel = repo.rel_path(Path::new(path))?;
            let opts = HistoryOptions { ignore_format: sub.get_flag("ignore-format") };
            let fa = repo.anchors(&rev, &rel)?;
            let target = fa.resolve(symbol)?;
            let entries = repo.history(&rev, fa.anchors[target].id, opts)?;
            let mut labels: HashMap<NodeId, (String, Option<String>)> =
                fa.anchors.iter().map(|a| (a.id, (a.kind.clone(), a.name.clone()))).collect();
            // Deleted or renamed-away anchors: label them from the version before.
            for en in &entries {
                for (p, e) in &en.edits {
                    if labels.contains_key(&e.id()) {
                        continue;
                    }
                    let Some(parent) = repo.change(&en.change)?.parents.first().copied() else { continue };
                    for at in [Some(parent), Some(en.change)].into_iter().flatten() {
                        if let Ok(old) = repo.anchors(&at, p) {
                            for a in old.anchors {
                                labels.entry(a.id).or_insert((a.kind, a.name));
                            }
                        }
                    }
                }
            }
            let label = |id: NodeId| label_of(labels.get(&id).map(|(k, n)| (k.as_str(), n.as_deref())));
            let kind = |id: NodeId| labels.get(&id).map(|(k, _)| k.clone());
            let mut out = std::io::stdout().lock();
            for en in &entries {
                let c = repo.change(&en.change)?;
                writeln!(out, "{} {} {}", en.change.short(), c.author, first_line(&c.message))?;
                if en.edits.is_empty() {
                    writeln!(out, "  + {} (initial)", label(fa.anchors[target].id))?;
                }
                for (_, e) in &en.edits {
                    write_edit(&mut out, e, &label, &kind)?;
                }
            }
            out.flush()?;
        }
        Some(("import", sub)) => {
            let repo = Repo::open(&cwd)?;
            let src = cwd.join(sub.get_one::<String>("git-dir").unwrap());
            let names: Vec<String> = sub.get_many::<String>("branch").map(|v| v.cloned().collect()).unwrap_or_default();
            let max = sub.get_one::<usize>("max-count").copied();
            let r = crate::import::import(&repo, &src, &names, max)?;
            let mut t = r.timings_us.clone();
            t.sort_unstable();
            let pct = |p: f64| t.get(((t.len() as f64 - 1.0) * p) as usize).map_or(0.0, |x| *x as f64 / 1000.0);
            println!(
                "Imported {} commit(s) ({} already imported); per commit: median {:.1} ms, p95 {:.1} ms",
                r.imported,
                r.skipped,
                pct(0.5),
                pct(0.95)
            );
            for (name, h) in r.bookmarks {
                println!("  {name} -> {}", h.short());
            }
        }
        Some(("export", sub)) => {
            let repo = Repo::open(&cwd)?;
            let target = cwd.join(sub.get_one::<String>("git-dir").unwrap());
            let names: Vec<String> = sub.get_many::<String>("bookmark").map(|v| v.cloned().collect()).unwrap_or_default();
            let r = crate::export::export(&repo, &target, &names)?;
            println!("Exported {} change(s) ({} already exported)", r.written, r.reused);
            for (name, oid) in r.refs {
                println!("  refs/heads/{name} -> {}", &oid.to_string()[..12]);
            }
        }
        Some(("cat", sub)) => {
            let repo = Repo::open(&cwd)?;
            let path = sub.get_one::<String>("path").unwrap();
            let rev_name = sub.get_one::<String>("rev").map(String::as_str).unwrap_or("HEAD");
            let rev = repo.resolve(rev_name)?;
            let rel = repo.rel_path(Path::new(path))?;
            let bytes = repo
                .read_file(Some(rev), &rel)?
                .with_context(|| format!("path not found at {rev_name}: {path}"))?;
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes)?;
            out.flush()?;
        }
        _ => unreachable!("subcommand_required"),
    }
    Ok(())
}

fn author(sub: &ArgMatches) -> String {
    sub.get_one::<String>("author")
        .cloned()
        .or_else(|| std::env::var("NIMT_AUTHOR").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "unknown".to_string())
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

fn short(id: NodeId) -> String {
    id.to_string()[..8].to_string()
}

fn label(fd: &FileDiff, id: NodeId) -> String {
    label_of(fd.labels.get(&id).map(|l| (l.kind.as_str(), l.name.as_deref())))
}

fn label_of(l: Option<(&str, Option<&str>)>) -> String {
    match l {
        Some((kind, Some(n))) => format!("{kind} {n}"),
        Some((kind, None)) => kind.to_string(),
        None => "anchor".to_string(),
    }
}

fn clip(s: &str) -> String {
    const MAX: usize = 40;
    if s.chars().count() <= MAX {
        format!("{s:?}")
    } else {
        format!("{:?}…", s.chars().take(MAX).collect::<String>())
    }
}

fn status_char(s: FileStatus) -> char {
    match s {
        FileStatus::Added => 'A',
        FileStatus::Deleted => 'D',
        FileStatus::Modified => 'M',
    }
}

fn write_file_diff(out: &mut impl Write, fd: &FileDiff) -> std::io::Result<()> {
    writeln!(out, "{} {}", status_char(fd.status), fd.path)?;
    if !fd.structural {
        return writeln!(out, "  (text change)");
    }
    for e in &fd.edits {
        write_edit(out, e, &|id| label(fd, id), &|id| fd.labels.get(&id).map(|l| l.kind.clone()))?;
    }
    Ok(())
}

fn write_edit(
    out: &mut impl Write,
    e: &Edit,
    label: &dyn Fn(NodeId) -> String,
    kind: &dyn Fn(NodeId) -> Option<String>,
) -> std::io::Result<()> {
    let id = e.id();
    let tag = format!("#{}", short(id));
    match e {
        Edit::Insert { .. } => writeln!(out, "  + {} {tag}", label(id))?,
        Edit::Delete { .. } => writeln!(out, "  - {} {tag}", label(id))?,
        Edit::Rename { old, new, .. } => {
            let kind = kind(id).unwrap_or_else(|| "anchor".to_string());
            writeln!(out, "  R {kind} {old} → {new} {tag}")?
        }
        Edit::Update { tokens, trivia_only: true, .. } => {
            debug_assert!(tokens.is_empty());
            writeln!(out, "  ~ {} {tag} (format)", label(id))?
        }
        Edit::Update { tokens, .. } => {
            let changes: Vec<String> =
                tokens.iter().map(|t| format!("{} → {}", clip(&t.old_text), clip(&t.new_text))).collect();
            writeln!(out, "  ~ {} {tag} {}", label(id), changes.join(", "))?
        }
        Edit::Move { new_parent, new_path, .. } => {
            let to = match new_parent {
                Some(p) => format!("into {} #{}", label(*p), short(*p)),
                None => "to top level".to_string(),
            };
            let path = new_path.as_ref().map(|p| format!(" in {p}")).unwrap_or_default();
            writeln!(out, "  > {} {tag} {to}{path}", label(id))?
        }
        Edit::Opaque { text_hunks, .. } => {
            writeln!(out, "  ? {} {tag} ({} text hunks)", label(id), text_hunks.len())?
        }
    }
    Ok(())
}

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Arg, ArgMatches, Command};
use nimt_store::Repo;

pub fn command() -> Command {
    Command::new("vcs")
        .about("Version control: init, commit, log, cat")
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
            let author = sub
                .get_one::<String>("author")
                .cloned()
                .or_else(|| std::env::var("NIMT_AUTHOR").ok().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "unknown".to_string());
            let h = repo.commit(msg, &author)?;
            println!("[{}] {}", h.short(), first_line(msg));
        }
        Some(("log", _)) => {
            let repo = Repo::open(&cwd)?;
            for (h, c) in repo.log()? {
                println!("{} {} {}", h.short(), c.author, first_line(&c.message));
            }
        }
        Some(("cat", sub)) => {
            let repo = Repo::open(&cwd)?;
            let path = sub.get_one::<String>("path").unwrap();
            let rev_name = sub.get_one::<String>("rev").map(String::as_str).unwrap_or("HEAD");
            let rev = repo.resolve(rev_name)?;
            let rel = repo_relative(repo.root(), &cwd, path)?;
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

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// Turn a path given relative to `cwd` into a `/`-separated path relative to `root`.
/// Resolved lexically so files absent from the working copy can still be read from history.
fn repo_relative(root: &Path, cwd: &Path, path: &str) -> Result<String> {
    let cwd = std::fs::canonicalize(cwd)?;
    let mut abs = PathBuf::new();
    for c in cwd.join(path).components() {
        match c {
            Component::ParentDir => {
                abs.pop();
            }
            Component::CurDir => {}
            other => abs.push(other.as_os_str()),
        }
    }
    let rel = abs
        .strip_prefix(root)
        .map_err(|_| anyhow::anyhow!("path is outside the repository: {path}"))?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c.as_os_str().to_str() {
            Some(s) => parts.push(s),
            None => bail!("path is not valid UTF-8: {path}"),
        }
    }
    Ok(parts.join("/"))
}

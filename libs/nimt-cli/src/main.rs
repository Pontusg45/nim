mod export;
mod git;
mod import;
mod mcp;
mod vcs;

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};

fn main() -> Result<()> {
    nimt_store::init_jobs_from_env();
    let matches = cli().get_matches();

    match matches.subcommand() {
        Some(("parse", sub)) => cmd_parse(sub),
        Some(("diff", sub)) => cmd_diff(sub),
        Some(("print", sub)) => cmd_print(sub),
        Some(("search", sub)) => cmd_search(sub),
        Some(("vcs", sub)) => vcs::run(sub),
        Some(("mcp", sub)) => mcp::run_mcp(sub),
        Some(("code", sub)) => mcp::run_code(sub),
        Some(("completions", sub)) => {
            let shell = *sub.get_one::<clap_complete::Shell>("shell").expect("required");
            clap_complete::generate(shell, &mut cli(), "nimt", &mut std::io::stdout());
            Ok(())
        }
        Some(("man", _)) => {
            clap_mangen::Man::new(cli()).render(&mut std::io::stdout())?;
            Ok(())
        }
        _ => {
            cli().print_help()?;
            Ok(())
        }
    }
}

fn cli() -> Command {
    Command::new("nimt")
        .about("Version control and tools on syntax trees (TypeScript, TSX, JavaScript, Rust)")
        .version(concat!(env!("CARGO_PKG_VERSION"), " (", env!("NIMT_GIT_SHA"), ")"))
        .subcommand_required(true)
        .subcommand(vcs::command())
        .subcommand(mcp::mcp_command())
        .subcommand(mcp::code_command())
        .subcommand(
            Command::new("completions")
                .about("Print shell completions (e.g. `nimt completions zsh > ~/.zfunc/_nimt`)")
                .arg(
                    Arg::new("shell")
                        .required(true)
                        .value_parser(clap::value_parser!(clap_complete::Shell))
                        .help("bash, zsh, fish, elvish or powershell"),
                ),
        )
        .subcommand(Command::new("man").about("Print the man page (roff); e.g. `nimt man > nimt.1`"))
        .subcommand(
            Command::new("parse")
                .about("Parse a source file (TypeScript, TSX, JavaScript or Rust) into .ast format")
                .arg(Arg::new("input").required(true).help("Source file"))
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .help("Output .ast file path"),
                ),
        )
        .subcommand(
            Command::new("diff")
                .about("Structural diff between two files or git revisions")
                .arg(Arg::new("old").required(true).help("Old file, ref:path, or ref1..ref2"))
                .arg(Arg::new("new").help("New file or ref:path")),
        )
        .subcommand(
            Command::new("print")
                .about("Display AST structure from a file")
                .arg(Arg::new("input").required(true).help("File to display (.ts or .ast)")),
        )
        .subcommand(
            Command::new("search")
                .about("Search AST for matching nodes")
                .arg(Arg::new("input").required(true).help("File to search (.ts or .ast)"))
                .arg(Arg::new("kind").short('k').long("kind").help("Filter by node kind"))
                .arg(Arg::new("identity").short('i').long("identity").help("Filter by identity (substring match)"))
                .arg(Arg::new("depth").short('d').long("depth").help("Maximum tree depth to search"))
                .arg(Arg::new("max").short('n').long("max").help("Maximum number of results")),
        )
}

fn detect_language(path: &std::path::Path) -> Result<nimt_core::Language> {
    nimt_core::Language::detect(path)
        .ok_or_else(|| anyhow::anyhow!("unsupported file type: {}", path.display()))
}

fn cmd_parse(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());

    let source =
        fs::read_to_string(&input).with_context(|| format!("reading {}", input.display()))?;

    let language = detect_language(&input)?;
    let ast = nimt_core::parser::parse(&source, language)
        .with_context(|| format!("parsing {}", input.display()))?;

    let output = matches
        .get_one::<String>("output")
        .map(PathBuf::from)
        .unwrap_or_else(|| input.with_extension("ast"));

    let mut file =
        fs::File::create(&output).with_context(|| format!("creating {}", output.display()))?;
    ast.write_to(&mut file)
        .with_context(|| format!("writing {}", output.display()))?;

    println!(
        "Parsed {} nodes, wrote {}",
        ast.nodes.len(),
        output.display()
    );
    Ok(())
}

enum DiffInput {
    Files { old: PathBuf, new: PathBuf },
    GitPair { old_rev: String, old_path: String, new_rev: String, new_path: String },
    GitRange { old_rev: String, new_rev: String },
}

fn resolve_diff_input(matches: &ArgMatches) -> Result<DiffInput> {
    let old_arg = matches.get_one::<String>("old").unwrap();

    // Check for ref1..ref2 multi-file syntax first
    if let Some(dots_pos) = old_arg.find("..") {
        let old_rev = &old_arg[..dots_pos];
        let new_rev = &old_arg[dots_pos + 2..];
        if !old_rev.is_empty() && !new_rev.is_empty() {
            return Ok(DiffInput::GitRange {
                old_rev: old_rev.to_string(),
                new_rev: new_rev.to_string(),
            });
        }
    }

    let new_arg = matches
        .get_one::<String>("new")
        .with_context(|| "missing <new> argument")?;

    // Check for ref:path syntax on both args
    if let (Some((old_rev, old_path)), Some((new_rev, new_path))) =
        (git::parse_ref_path(old_arg), git::parse_ref_path(new_arg))
    {
        return Ok(DiffInput::GitPair {
            old_rev: old_rev.to_string(),
            old_path: old_path.to_string(),
            new_rev: new_rev.to_string(),
            new_path: new_path.to_string(),
        });
    }

    // Fall back to file paths
    Ok(DiffInput::Files {
        old: PathBuf::from(old_arg),
        new: PathBuf::from(new_arg),
    })
}

fn execute_diff(input: DiffInput) -> Result<()> {
    match input {
        DiffInput::Files { old, new } => {
            let old_ast = load_ast(&old)?;
            let new_ast = load_ast(&new)?;
            diff_and_print(&old_ast, &new_ast);
        }
        DiffInput::GitPair { old_rev, old_path, new_rev, new_path } => {
            let repo = git::discover_repo()?;
            let old_source = git::resolve_file(&repo, &old_rev, std::path::Path::new(&old_path))?
                .ok_or_else(|| anyhow::anyhow!("'{old_path}' not found at '{old_rev}'"))?;
            let new_source = git::resolve_file(&repo, &new_rev, std::path::Path::new(&new_path))?
                .ok_or_else(|| anyhow::anyhow!("'{new_path}' not found at '{new_rev}'"))?;
            let lang = detect_language(std::path::Path::new(&old_path))?;
            let old_ast = nimt_core::parser::parse(&old_source, lang)
                .with_context(|| format!("parsing {old_rev}:{old_path}"))?;
            let new_ast = nimt_core::parser::parse(&new_source, lang)
                .with_context(|| format!("parsing {new_rev}:{new_path}"))?;
            diff_and_print(&old_ast, &new_ast);
        }
        DiffInput::GitRange { old_rev, new_rev } => {
            execute_diff_range(&old_rev, &new_rev)?;
        }
    }
    Ok(())
}

fn cmd_diff(matches: &ArgMatches) -> Result<()> {
    let input = resolve_diff_input(matches)?;
    execute_diff(input)
}

fn diff_and_print(old_ast: &nimt_core::format::AstFile, new_ast: &nimt_core::format::AstFile) {
    let result = nimt_diff::diff(old_ast, new_ast);
    if result.edits.is_empty() {
        println!("No structural changes");
    } else {
        for edit in &result.edits {
            println!("{edit}");
        }
    }
}

fn execute_diff_range(old_rev: &str, new_rev: &str) -> Result<()> {
    let repo = git::discover_repo()?;
    let changed = git::changed_files(&repo, old_rev, new_rev)?;

    if changed.is_empty() {
        println!("No supported source files changed between {old_rev} and {new_rev}");
        return Ok(());
    }

    let mut total_edits = 0;
    let mut files_with_changes = 0;

    for path in &changed {
        let old_source = git::resolve_file(&repo, old_rev, path)?;
        let new_source = git::resolve_file(&repo, new_rev, path)?;
        let lang = detect_language(path)?;

        let old_ast = match old_source.filter(|s| !s.is_empty()) {
            None => nimt_core::format::AstFile::new(lang.id(), [0u8; 32]),
            Some(src) => nimt_core::parser::parse(&src, lang)
                .with_context(|| format!("parsing {old_rev}:{}", path.display()))?,
        };

        let new_ast = match new_source.filter(|s| !s.is_empty()) {
            None => nimt_core::format::AstFile::new(lang.id(), [0u8; 32]),
            Some(src) => nimt_core::parser::parse(&src, lang)
                .with_context(|| format!("parsing {new_rev}:{}", path.display()))?,
        };

        let result = nimt_diff::diff(&old_ast, &new_ast);

        if !result.edits.is_empty() {
            files_with_changes += 1;
            println!("{}:", path.display());
            for edit in &result.edits {
                println!("{edit}");
            }
            total_edits += result.edits.len();
            println!();
        }
    }

    println!("{files_with_changes} file(s) changed, {total_edits} edit(s)");
    Ok(())
}

fn cmd_print(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());

    let ast = load_ast(&input)?;

    let output = nimt_core::render::render_tree(&ast);
    print!("{output}");

    Ok(())
}

fn cmd_search(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());
    let ast = load_ast(&input)?;
    let query = nimt_core::search::SearchQuery {
        kind: matches.get_one::<String>("kind").cloned(),
        identity: matches.get_one::<String>("identity").cloned(),
        max_depth: matches.get_one::<String>("depth")
            .map(|s| s.parse::<usize>()).transpose()
            .with_context(|| "invalid --depth value")?,
        max_results: matches.get_one::<String>("max")
            .map(|s| s.parse::<usize>()).transpose()
            .with_context(|| "invalid --max value")?,
    };
    let results = nimt_core::search::search(&ast, &query);
    if results.is_empty() {
        println!("No matches");
    } else {
        for m in &results {
            let id = m.identity.as_deref().unwrap_or("");
            let indent = "  ".repeat(m.depth);
            println!("{indent}{}: {} [{}..{}]", m.kind, id, m.span_start, m.span_end);
        }
        println!("\n{} match(es)", results.len());
    }
    Ok(())
}

fn load_ast(path: &std::path::Path) -> Result<nimt_core::format::AstFile> {
    let format = if path.extension().is_some_and(|e| e == "ast") {
        nimt_core::load::SourceFormat::AstBinary
    } else {
        nimt_core::load::SourceFormat::Source(detect_language(path)?)
    };
    let mut file =
        fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    nimt_core::load::load_ast(&mut file, format)
        .with_context(|| format!("loading {}", path.display()))
}


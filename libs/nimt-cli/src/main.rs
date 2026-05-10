use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};

fn main() -> Result<()> {
    let matches = cli().get_matches();

    match matches.subcommand() {
        Some(("parse", sub)) => cmd_parse(sub),
        Some(("diff", sub)) => cmd_diff(sub),
        Some(("print", sub)) => cmd_print(sub),
        Some(("search", sub)) => cmd_search(sub),
        _ => {
            cli().print_help()?;
            Ok(())
        }
    }
}

fn cli() -> Command {
    Command::new("nimt")
        .about("AST-based version control system")
        .subcommand_required(true)
        .subcommand(
            Command::new("parse")
                .about("Parse a TypeScript file into .ast format")
                .arg(Arg::new("input").required(true).help("TypeScript source file"))
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .help("Output .ast file path"),
                ),
        )
        .subcommand(
            Command::new("diff")
                .about("Structural diff between two files")
                .arg(Arg::new("old").required(true).help("Old file (.ts or .ast)"))
                .arg(Arg::new("new").required(true).help("New file (.ts or .ast)")),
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
                .arg(Arg::new("identity").short('i').long("identity").help("Filter by identity (substring match)")),
        )
}

fn cmd_parse(matches: &ArgMatches) -> Result<()> {
    let input = PathBuf::from(matches.get_one::<String>("input").unwrap());

    let source =
        fs::read_to_string(&input).with_context(|| format!("reading {}", input.display()))?;

    let language = nimt_core::Language::from_extension(&input);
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

fn cmd_diff(matches: &ArgMatches) -> Result<()> {
    let old_path = PathBuf::from(matches.get_one::<String>("old").unwrap());
    let new_path = PathBuf::from(matches.get_one::<String>("new").unwrap());

    let old_ast = load_ast(&old_path)?;
    let new_ast = load_ast(&new_path)?;

    let result = nimt_diff::diff(&old_ast, &new_ast);

    if result.edits.is_empty() {
        println!("No structural changes");
    } else {
        for edit in &result.edits {
            println!("{edit}");
        }
    }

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
    };
    let results = nimt_core::search::search(&ast, &query);
    if results.is_empty() {
        println!("No matches");
    } else {
        for m in &results {
            let id = m.identity.as_deref().unwrap_or("");
            println!("{}: {} [{}..{}]", m.kind, id, m.span_start, m.span_end);
        }
        println!("\n{} match(es)", results.len());
    }
    Ok(())
}

fn load_ast(path: &std::path::Path) -> Result<nimt_core::format::AstFile> {
    let format = if path.extension().is_some_and(|e| e == "ast") {
        nimt_core::load::SourceFormat::AstBinary
    } else {
        nimt_core::load::SourceFormat::Source(nimt_core::Language::from_extension(path))
    };
    let mut file =
        fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    nimt_core::load::load_ast(&mut file, format)
        .with_context(|| format!("loading {}", path.display()))
}


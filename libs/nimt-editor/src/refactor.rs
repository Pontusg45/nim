//! Smarter structural edits (spec §7.3): extract to function, swap
//! arguments / parameters, select siblings, duplicate a statement. Pure
//! logic over text; the view applies the result like any other command.
//!
//! Extract to function: the selection must be one or more whole, adjacent
//! statements inside a function. The new function takes the locals the
//! selection reads from outside as parameters (in order of first use; TS
//! and Rust types come from the definition's annotation when it has one, a
//! Rust parameter without one gets a `/* type */` placeholder, a TS one is
//! left untyped). One local assigned or declared in the selection and used
//! afterwards is returned (`return x;` / tail expression) and assigned at the
//! call site; several are refused. It is placed as a top-level function
//! before the enclosing top-level declaration, except when the selection
//! uses `this` / `self`: then it becomes a sibling method placed right
//! before the enclosing method and called through `this.` / `self.`.
//! Selections with `return`, `break`/`continue` leaving the selection,
//! `await`, `yield` or Rust `?` are refused, since they cannot move.

use crate::commands::{anchor_at, error_count, span, tree, CommandEdit, Direction};
use nimt_core::anchor::AnchorTree;
use nimt_core::Language;
use nimt_store::Locate;
use std::ops::Range;
use tree_sitter::{Node, Parser};

/// The result of an extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct Extraction {
    pub edit: CommandEdit,
    /// One intent per moved statement: old start offset, kind, where to find
    /// it afterwards.
    pub intents: Vec<(usize, String, Locate)>,
    /// Offset (in the new text) of the new function's name at the call site,
    /// where the rename session starts.
    pub rename_at: usize,
}

fn ts_parse(text: &str, lang: Language) -> Option<tree_sitter::Tree> {
    let mut p = Parser::new();
    p.set_language(&(lang.spec().ts_language)()).ok()?;
    p.parse(text, None)
}

const FN_KINDS: &[&str] = &[
    "function_declaration", "generator_function_declaration", "function_expression", "generator_function",
    "arrow_function", "method_definition", "function_item", "closure_expression",
];
const LOOP_KINDS: &[&str] = &[
    "for_statement", "for_in_statement", "while_statement", "do_statement", "for_expression", "while_expression",
    "loop_expression",
];
/// Anchor kinds an extractable function can be (the closest enclosing one).
const FN_ANCHORS: &[&str] = &["function_declaration", "generator_function_declaration", "method_definition", "function_item"];

#[derive(Default)]
struct Scan {
    refusal: Option<String>,
    uses_self: bool,
}

fn scan(n: Node, r: &Range<usize>, in_fn: bool, in_loop: bool, out: &mut Scan) {
    if n.end_byte() <= r.start || n.start_byte() >= r.end || out.refusal.is_some() {
        return;
    }
    let inside = n.start_byte() >= r.start && n.end_byte() <= r.end;
    let (mut in_fn, mut in_loop) = (in_fn, in_loop);
    if inside {
        let k = n.kind();
        let refuse = |what: &str| Some(format!("cannot extract: selection contains `{what}`"));
        match k {
            "this" | "self" => out.uses_self = true,
            "return_statement" | "return_expression" if !in_fn => out.refusal = refuse("return"),
            "break_statement" | "break_expression" if !in_fn && !in_loop => out.refusal = refuse("break"),
            "continue_statement" | "continue_expression" if !in_fn && !in_loop => out.refusal = refuse("continue"),
            "await_expression" if !in_fn => out.refusal = refuse("await"),
            "yield_expression" if !in_fn => out.refusal = refuse("yield"),
            "try_expression" if !in_fn => out.refusal = refuse("?"),
            _ => {}
        }
        if FN_KINDS.contains(&k) {
            in_fn = true;
            in_loop = false;
        } else if LOOP_KINDS.contains(&k) {
            in_loop = true;
        }
    }
    let mut c = n.walk();
    let kids: Vec<Node> = n.children(&mut c).collect();
    for k in kids {
        scan(k, r, in_fn, in_loop, out);
    }
}

fn indent_of(text: &str, offset: usize) -> &str {
    let ls = text[..offset].rfind('\n').map_or(0, |p| p + 1);
    let line = &text[ls..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// Start of the line `offset` is on, moved up over directly preceding
/// comment / attribute lines (they belong to the declaration).
fn decl_line_start(text: &str, offset: usize) -> usize {
    let mut ls = text[..offset].rfind('\n').map_or(0, |p| p + 1);
    while ls > 0 {
        let prev_start = text[..ls - 1].rfind('\n').map_or(0, |p| p + 1);
        let prev = text[prev_start..ls].trim();
        if prev.starts_with("//") || prev.starts_with("/*") || prev.starts_with('*') || prev.starts_with("#[") || prev.starts_with("@") {
            ls = prev_start;
        } else {
            break;
        }
    }
    ls
}

/// Type annotation of the local defined by the identifier at `def`.
fn type_text(text: &str, root: Node, def: &Range<usize>, lang: Language) -> Option<String> {
    let mut n = root.descendant_for_byte_range(def.start, def.end)?;
    loop {
        match n.kind() {
            "required_parameter" | "optional_parameter" | "variable_declarator" | "parameter" | "let_declaration" => {
                let t = n.child_by_field_name("type")?;
                let s = text.get(t.start_byte()..t.end_byte())?;
                // TS annotations carry their own colon.
                return Some(if lang == Language::Rust { s.to_string() } else { s.trim_start_matches(':').trim().to_string() });
            }
            "statement_block" | "block" | "function_declaration" | "function_item" => return None,
            _ => n = n.parent()?,
        }
    }
}

fn all_stmt_kind(k: &str) -> bool {
    k.ends_with("statement") || k.ends_with("declaration")
}

/// The sibling anchors wholly covered by `r` and nothing else: (parent,
/// anchor indices), `r` being their exact extent (after trimming blanks).
fn covered(t: &AnchorTree, text: &str, r: &Range<usize>) -> Option<(Option<usize>, Vec<usize>, Range<usize>)> {
    let s = r.start + (text[r.clone()].len() - text[r.clone()].trim_start().len());
    let e = r.end - (text[r.clone()].len() - text[r.clone()].trim_end().len());
    if s >= e {
        return None;
    }
    let inside = |i: usize| s <= span(t, i).start && span(t, i).end <= e;
    let tops: Vec<usize> = (0..t.len()).filter(|&i| inside(i) && !t.anchors[i].parent.is_some_and(inside)).collect();
    let first = *tops.first()?;
    let parent = t.anchors[first].parent;
    if tops.iter().any(|&i| t.anchors[i].parent != parent) || span(t, first).start != s || span(t, *tops.last()?).end != e {
        return None;
    }
    // Whole run of siblings: nothing but blanks and comments between them.
    for w in tops.windows(2) {
        let gap = &text[span(t, w[0]).end..span(t, w[1]).start];
        if gap.lines().any(|l| !l.trim().is_empty() && !l.trim().starts_with("//")) {
            return None;
        }
    }
    Some((parent, tops, s..e))
}

fn unique_name(text: &str) -> String {
    let mut n = "extracted".to_string();
    let mut i = 1;
    while text.contains(&n) {
        i += 1;
        n = format!("extracted{i}");
    }
    n
}

/// Extract the statements in `sel` into a new function (see module docs).
pub fn extract_function(text: &str, lang: Language, sel: Range<usize>) -> Result<Extraction, String> {
    let rust = lang == Language::Rust;
    let t = tree(text, lang).ok_or("cannot extract: file does not parse cleanly")?;
    let not_whole = || "cannot extract: select whole statements inside a function".to_string();
    let (parent, stmts, r) = covered(&t, text, &sel).ok_or_else(not_whole)?;
    if !stmts.iter().all(|&i| all_stmt_kind(&t.anchors[i].kind)) {
        return Err(not_whole());
    }
    // Enclosing function and top-level declaration.
    let mut f = parent;
    while let Some(i) = f {
        if FN_ANCHORS.contains(&t.anchors[i].kind.as_str()) {
            break;
        }
        f = t.anchors[i].parent;
    }
    let f = f.ok_or_else(not_whole)?;
    let mut root_anchor = f;
    while let Some(p) = t.anchors[root_anchor].parent {
        root_anchor = p;
    }

    let tree_ts = ts_parse(text, lang).ok_or("cannot extract: parse failed")?;
    let mut sc = Scan::default();
    scan(tree_ts.root_node(), &r, false, false, &mut sc);
    if let Some(m) = sc.refusal {
        return Err(m);
    }
    let cap = crate::scope::captures(text, lang, r.clone()).ok_or("cannot extract: scope analysis failed")?;
    if cap.live_out.len() > 1 {
        return Err("cannot extract: several variables are used after the selection".into());
    }

    // Method or free function.
    let f_kind = t.anchors[f].kind.as_str();
    let as_method = sc.uses_self && (f_kind == "method_definition" || rust);
    if sc.uses_self && !as_method {
        return Err("cannot extract: selection uses `this` outside a method".into());
    }
    let f_span = span(&t, f);
    let self_param = if as_method && rust {
        let n = tree_ts.root_node().descendant_for_byte_range(f_span.start, f_span.start + 1).and_then(|mut n| {
            while n.kind() != "function_item" {
                n = n.parent()?;
            }
            n.child_by_field_name("parameters")
        });
        let sp = n.and_then(|p| {
            let mut c = p.walk();
            let found = p.children(&mut c).find(|k| k.kind() == "self_parameter");
            found.map(|k| text[k.start_byte()..k.end_byte()].to_string())
        });
        Some(sp.ok_or("cannot extract: selection uses `self` outside a method")?)
    } else {
        None
    };
    let is_static = as_method && !rust && text[f_span.clone()].starts_with("static");

    let name = unique_name(text);
    let root_node = tree_ts.root_node();
    // Parameters.
    let mut params: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    for v in &cap.free {
        let ty = type_text(text, root_node, &v.def, lang);
        args.push(v.name.clone());
        params.push(match (rust, ty) {
            (true, Some(ty)) => format!("{}{}: {ty}", if v.assigned { "mut " } else { "" }, v.name),
            (true, None) => format!("{}{}: /* type */", if v.assigned { "mut " } else { "" }, v.name),
            (false, Some(ty)) => format!("{}: {ty}", v.name),
            (false, None) => v.name.clone(),
        });
    }
    if let Some(sp) = &self_param {
        params.insert(0, sp.clone());
    }
    // Returned value.
    let out_var = cap.live_out.first();
    let out_ty = out_var.and_then(|v| type_text(text, root_node, &v.def, lang));

    // Body.
    let base = indent_of(text, r.start).to_string();
    let f_indent_src = indent_of(text, f_span.start).to_string();
    let ind = if as_method { f_indent_src.clone() } else { String::new() };
    let unit = if parent == Some(f) && base.len() > f_indent_src.len() && base.starts_with(&f_indent_src) && base.len() - f_indent_src.len() <= 8 {
        base[f_indent_src.len()..].to_string()
    } else if rust {
        "    ".to_string()
    } else {
        "  ".to_string()
    };
    let pad = format!("{ind}{unit}");
    let mut body = String::new();
    for (i, line) in text[r.clone()].split('\n').enumerate() {
        let line = if i == 0 { line } else { line.strip_prefix(base.as_str()).unwrap_or(line.trim_start()) };
        if i > 0 {
            body.push('\n');
        }
        if !line.trim().is_empty() {
            body.push_str(&pad);
            body.push_str(line.trim_end_matches('\r'));
        }
    }
    if let Some(v) = out_var {
        body.push('\n');
        body.push_str(&pad);
        body.push_str(&if rust { v.name.clone() } else { format!("return {};", v.name) });
    }
    let ret = match (rust, out_var) {
        (true, Some(_)) => format!(" -> {}", out_ty.clone().unwrap_or_else(|| "/* type */".into())),
        _ => String::new(),
    };
    let head = match (rust, as_method) {
        (true, _) => format!("fn {name}"),
        (false, true) => format!("{}{name}", if is_static { "static " } else { "" }),
        (false, false) => format!("function {name}"),
    };
    let new_fn = format!("{ind}{head}({}){ret} {{\n{body}\n{ind}}}\n\n", params.join(", "));

    // Call site.
    let recv = match (as_method, rust) {
        (true, true) => "self.",
        (true, false) => "this.",
        _ => "",
    };
    let call = format!("{recv}{name}({})", args.join(", "));
    let (prefix, call_text) = match out_var {
        None => (String::new(), format!("{call};")),
        Some(v) if v.declared_inside => {
            let decl = stmts.iter().find(|&&i| span(&t, i).contains(&v.def.start)).map(|&i| span(&t, i));
            let src = decl.map(|d| &text[d.start..v.def.start]).unwrap_or("");
            let kw = if rust {
                if src.contains("mut ") { "let mut".to_string() } else { "let".to_string() }
            } else {
                ["const", "let", "var"].into_iter().find(|k| src.starts_with(*k)).unwrap_or("let").to_string()
            };
            (format!("{kw} {} = ", v.name), format!("{kw} {} = {call};", v.name))
        }
        Some(v) => (format!("{} = ", v.name), format!("{} = {call};", v.name)),
    };

    // Where it goes, and the single edit covering insertion and call.
    let at = if as_method { f_span.start } else { span(&t, root_anchor).start };
    let ins = decl_line_start(text, at);
    let mut new_text = String::with_capacity(text.len() + new_fn.len());
    new_text.push_str(&new_fn);
    new_text.push_str(&text[ins..r.start]);
    let rename_at = ins + new_text.len() + prefix.len();
    new_text.push_str(&call_text);
    let rename_at = rename_at + recv.len();

    let mut after = text.to_string();
    after.replace_range(ins..r.end, &new_text);
    // Type placeholders are not valid syntax: only check when there are none.
    if !new_fn.contains("/* type */") && error_count(&after, lang) > error_count(text, lang) {
        return Err("cannot extract: the result would not parse".into());
    }
    let intents = stmts
        .iter()
        .map(|&i| {
            let a = &t.anchors[i];
            (a.span.0 as usize, a.kind.clone(), Locate::Shape(a.shape_hash))
        })
        .collect();
    Ok(Extraction {
        edit: CommandEdit { range: ins..r.end, text: new_text, cursor: rename_at, intent: None },
        intents,
        rename_at,
    })
}

const LIST_KINDS: &[&str] = &[
    "arguments", "formal_parameters", "parameters", "array", "array_expression", "tuple_expression",
    "type_arguments", "type_parameters",
];

/// Swap the argument / parameter at `offset` with its previous / next one.
pub fn swap_siblings(text: &str, lang: Language, offset: usize, dir: Direction) -> Result<CommandEdit, String> {
    let none = || "no argument or parameter here".to_string();
    let tr = ts_parse(text, lang).ok_or_else(none)?;
    let root = tr.root_node();
    let element = |o: usize| -> Option<Node> {
        let mut n = root.descendant_for_byte_range(o, o)?;
        loop {
            let p = n.parent()?;
            if LIST_KINDS.contains(&p.kind()) && n.is_named() && !n.kind().contains("comment") {
                return Some(n);
            }
            n = p;
        }
    };
    let me = element(offset).or_else(|| element(offset.saturating_sub(1))).ok_or_else(none)?;
    let list = me.parent().ok_or_else(none)?;
    let mut c = list.walk();
    let items: Vec<Node> = list.named_children(&mut c).filter(|n| !n.kind().contains("comment")).collect();
    let k = items.iter().position(|n| n.id() == me.id()).ok_or_else(none)?;
    let other = match dir {
        Direction::Up => k.checked_sub(1).and_then(|j| items.get(j)),
        Direction::Down => items.get(k + 1),
    }
    .ok_or("already at the end of the list")?;
    if me.kind() == "self_parameter" || other.kind() == "self_parameter" {
        return Err("cannot move `self`".into());
    }
    let (m, o) = (me.start_byte()..me.end_byte(), other.start_byte()..other.end_byte());
    let (first, second) = if m.start < o.start { (m.clone(), o.clone()) } else { (o.clone(), m.clone()) };
    let between = &text[first.end..second.start];
    let new = format!("{}{between}{}", &text[second.clone()], &text[first.clone()]);
    let me_start = if m.start < o.start { first.start + second.len() + between.len() } else { first.start };
    let mut after = text.to_string();
    after.replace_range(first.start..second.end, &new);
    if error_count(&after, lang) > error_count(text, lang) {
        return Err("swap would not parse".into());
    }
    Ok(CommandEdit {
        range: first.start..second.end,
        text: new,
        cursor: me_start + offset.saturating_sub(m.start).min(m.len()),
        intent: None,
    })
}

/// Grow `sel` to all sibling anchors of the innermost anchor around it; when
/// it already is that, to the parent's siblings, and so on.
pub fn select_siblings(text: &str, lang: Language, sel: Range<usize>) -> Option<Range<usize>> {
    let t = tree(text, lang)?;
    let mut cur = (0..t.len())
        .filter(|&i| span(&t, i).start <= sel.start && sel.end <= span(&t, i).end)
        .min_by_key(|&i| span(&t, i).len());
    while let Some(i) = cur {
        let sibs = t.children_of(t.anchors[i].parent);
        let r = span(&t, *sibs.first()?).start..span(&t, *sibs.last()?).end;
        if r != sel && r.start <= sel.start && sel.end <= r.end {
            return Some(r);
        }
        cur = t.anchors[i].parent;
    }
    None
}

/// Duplicate the anchor at the cursor (or the selected statements) right
/// after itself; the cursor moves to the same place in the copy.
pub fn duplicate_statement(text: &str, lang: Language, sel: Range<usize>, cursor: usize) -> Option<CommandEdit> {
    let t = tree(text, lang)?;
    let r = if sel.is_empty() {
        span(&t, anchor_at(&t, cursor)?)
    } else if let Some((_, _, r)) = covered(&t, text, &sel) {
        r
    } else {
        // Not a clean run of statements: the anchor around the selection.
        let i = (0..t.len())
            .filter(|&i| span(&t, i).start <= sel.start && sel.end <= span(&t, i).end)
            .min_by_key(|&i| span(&t, i).len())?;
        span(&t, i)
    };
    let own_line = text[..r.start].rfind('\n').map_or(0, |p| p + 1);
    let lead = &text[own_line..r.start];
    let sep = if lead.trim().is_empty() { format!("\n{lead}") } else { " ".to_string() };
    let copy = &text[r.clone()];
    Some(CommandEdit {
        range: r.end..r.end,
        text: format!("{sep}{copy}"),
        cursor: r.end + sep.len() + cursor.saturating_sub(r.start).min(r.len()),
        intent: None,
    })
}

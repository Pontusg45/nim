use nimt_core::Language::{Rust, TypeScript};
use nimt_editor::commands::{CommandEdit, Direction};
use nimt_editor::refactor::{duplicate_statement, extract_function, select_siblings, swap_siblings};
use nimt_store::Locate;

fn apply(text: &str, e: &CommandEdit) -> String {
    let mut s = text.to_string();
    s.replace_range(e.range.clone(), &e.text);
    s
}

fn sel(src: &str, from: &str, to: &str) -> std::ops::Range<usize> {
    let a = src.find(from).unwrap();
    let b = src[a..].find(to).unwrap() + a + to.len();
    a..b
}

const TS: &str = "function f(p: number, q = 2) {\n  let y = p;\n  y = y + q;\n  console.log(y, p);\n}\n";

#[test]
fn ts_extract_with_params_and_return() {
    // `let y = p; y = y + q;` : reads p and q, y is used afterwards.
    let r = sel(TS, "let y = p;", "y = y + q;");
    let x = extract_function(TS, TypeScript, r).unwrap();
    let out = apply(TS, &x.edit);
    assert_eq!(
        out,
        "function extracted(p: number, q) {\n  let y = p;\n  y = y + q;\n  return y;\n}\n\nfunction f(p: number, q = 2) {\n  let y = extracted(p, q);\n  console.log(y, p);\n}\n"
    );
    assert_eq!(&out[x.rename_at..x.rename_at + 9], "extracted");
    assert_eq!(x.intents.len(), 2);
    assert_eq!(x.intents[0].0, TS.find("let y").unwrap());
    assert!(matches!(x.intents[0].2, Locate::Shape(_)));
}

#[test]
fn ts_extract_assigned_outside_variable() {
    let src = "function f(a: number) {\n  let t = 0;\n  t = t + a;\n  use(t);\n}\n";
    let x = extract_function(src, TypeScript, sel(src, "t = t + a;", "t = t + a;")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.contains("function extracted(t, a: number) {\n  t = t + a;\n  return t;\n}"), "{out}");
    assert!(out.contains("  t = extracted(t, a);\n  use(t);"), "{out}");
}

#[test]
fn ts_extract_no_result_is_a_plain_call() {
    let r = sel(TS, "console.log(y, p);", "console.log(y, p);");
    let x = extract_function(TS, TypeScript, r).unwrap();
    let out = apply(TS, &x.edit);
    assert!(out.starts_with("function extracted(y, p: number) {\n  console.log(y, p);\n}\n\nfunction f"), "{out}");
    assert!(out.contains("  extracted(y, p);\n}"), "{out}");
}

#[test]
fn ts_extract_in_method_uses_this() {
    let src = "export class K {\n  m(a: number) {\n    this.n += 1;\n    foo(a);\n  }\n}\n";
    let x = extract_function(src, TypeScript, sel(src, "this.n += 1;", "foo(a);")).unwrap();
    let out = apply(src, &x.edit);
    assert_eq!(
        out,
        "export class K {\n  extracted(a: number) {\n    this.n += 1;\n    foo(a);\n  }\n\n  m(a: number) {\n    this.extracted(a);\n  }\n}\n"
    );
    assert_eq!(&out[x.rename_at..x.rename_at + 9], "extracted");
}

#[test]
fn ts_extract_method_without_this_is_top_level() {
    let src = "// doc\nexport class K {\n  m(a: number) {\n    foo(a);\n    bar();\n  }\n}\n";
    let x = extract_function(src, TypeScript, sel(src, "foo(a);", "bar();")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.starts_with("function extracted(a: number) {\n  foo(a);\n  bar();\n}\n\n// doc\nexport class K"), "{out}");
}

#[test]
fn ts_extract_refusals() {
    let src = "async function f(a: number) {\n  for (;;) {\n    break;\n  }\n  await g(a);\n  return a;\n}\n";
    let err = |from: &str, to: &str| extract_function(src, TypeScript, sel(src, from, to)).unwrap_err();
    assert!(err("await g(a);", "await g(a);").contains("await"));
    assert!(err("return a;", "return a;").contains("return"));
    // A `break` inside its own loop moves fine.
    assert!(extract_function(src, TypeScript, sel(src, "for (;;) {", "}\n  await").clone()).is_err()); // ends mid-statement
    assert!(extract_function(src, TypeScript, sel(src, "for (;;) {\n    break;\n  }", "}")).is_ok());
    // Not whole statements.
    assert!(err("g(a)", "g(a)").contains("whole statements"));
    let brk = "function f() {\n  while (1) {\n    a();\n    break;\n  }\n}\n";
    let e = extract_function(brk, TypeScript, sel(brk, "a();", "break;")).unwrap_err();
    assert!(e.contains("break"), "{e}");
    // Top-level statements are not in a function.
    let top = "a();\nb();\n";
    assert!(extract_function(top, TypeScript, 0..10).is_err());
}

#[test]
fn ts_extract_two_results_refused() {
    let src = "function f() {\n  const a = 1;\n  const b = 2;\n  use(a, b);\n}\n";
    let e = extract_function(src, TypeScript, sel(src, "const a = 1;", "const b = 2;")).unwrap_err();
    assert!(e.contains("several"), "{e}");
}

const RS: &str = "struct S;\nimpl S {\n    fn m(&mut self, a: u32, b: &str) -> u32 {\n        let x: u32 = 1;\n        self.n += a;\n        foo(b);\n        x\n    }\n}\nfn f(p: u32, q: u32) {\n    let mut y: u32 = p;\n    y = y + q;\n    println!(\"{}\", y);\n}\n";

#[test]
fn rust_extract_with_types_and_tail_return() {
    let x = extract_function(RS, Rust, sel(RS, "let mut y: u32 = p;", "y = y + q;")).unwrap();
    let out = apply(RS, &x.edit);
    assert!(out.contains("fn extracted(p: u32, q: u32) -> u32 {\n    let mut y: u32 = p;\n    y = y + q;\n    y\n}\n\nfn f(p: u32, q: u32) {\n    let mut y = extracted(p, q);\n"), "{out}");
}

#[test]
fn rust_extract_typed_result_and_self() {
    let x = extract_function(RS, Rust, sel(RS, "let x: u32 = 1;", "self.n += a;")).unwrap();
    let out = apply(RS, &x.edit);
    assert!(out.contains("    fn extracted(&mut self, a: u32) -> u32 {\n        let x: u32 = 1;\n        self.n += a;\n        x\n    }\n\n    fn m(&mut self"), "{out}");
    assert!(out.contains("        let x = self.extracted(a);\n        foo(b);\n"), "{out}");
    assert_eq!(&out[x.rename_at..x.rename_at + 9], "extracted");
}

#[test]
fn rust_extract_refuses_question_mark_and_return() {
    let src = "fn f() -> Option<u32> {\n    let a = g()?;\n    h(a);\n    Some(1)\n}\nfn k() {\n    if c() {\n        return;\n    }\n}\n";
    let e = extract_function(src, Rust, sel(src, "let a = g()?;", "h(a);")).unwrap_err();
    assert!(e.contains('?'), "{e}");
    let e = extract_function(src, Rust, sel(src, "if c()", "    }")).unwrap_err();
    assert!(e.contains("return"), "{e}");
}

#[test]
fn swap_arguments_and_parameters() {
    let src = "function f(a: number, b: string) {\n  g(1, [x, y], \"z\");\n}\n";
    let at = src.find("a: number").unwrap() + 3;
    let e = swap_siblings(src, TypeScript, at, Direction::Down).unwrap();
    let out = apply(src, &e);
    assert!(out.starts_with("function f(b: string, a: number) {"));
    assert_eq!(&out[e.cursor - 3..e.cursor + 6], "a: number");

    // Innermost list wins; the cursor follows.
    let at = src.find("x,").unwrap();
    let e = swap_siblings(src, TypeScript, at, Direction::Down).unwrap();
    assert!(apply(src, &e).contains("g(1, [y, x], \"z\")"));
    assert_eq!(&apply(src, &e)[e.cursor..e.cursor + 1], "x");
    let at = src.find("\"z\"").unwrap();
    let e = swap_siblings(src, TypeScript, at, Direction::Up).unwrap();
    assert!(apply(src, &e).contains("g(1, \"z\", [x, y])"));
    // Edges refuse.
    assert!(swap_siblings(src, TypeScript, src.find("a: number").unwrap(), Direction::Up).is_err());
    assert!(swap_siblings(src, TypeScript, 0, Direction::Up).is_err());
}

#[test]
fn swap_rust_parameters_but_not_self() {
    let src = "impl S {\n    fn m(&self, a: u32, b: u32) {\n        f(a, b);\n    }\n}\n";
    let at = src.find("a: u32").unwrap();
    assert!(swap_siblings(src, Rust, at, Direction::Up).is_err());
    let e = swap_siblings(src, Rust, at, Direction::Down).unwrap();
    assert!(apply(src, &e).contains("fn m(&self, b: u32, a: u32)"));
    let at = src.find("f(a, b)").unwrap() + 2;
    let e = swap_siblings(src, Rust, at, Direction::Down).unwrap();
    assert!(apply(src, &e).contains("f(b, a);"));
}

const BLOCK: &str = "function f() {\n  a();\n  b(1);\n  c();\n}\nfunction g() {}\n";

#[test]
fn select_siblings_grows_then_goes_up() {
    let at = BLOCK.find("b(1)").unwrap() + 1;
    let r = select_siblings(BLOCK, TypeScript, at..at).unwrap();
    assert_eq!(&BLOCK[r.clone()], "a();\n  b(1);\n  c();");
    let r2 = select_siblings(BLOCK, TypeScript, r).unwrap();
    assert_eq!(&BLOCK[r2.clone()], &BLOCK[..BLOCK.len() - 1]);
    assert!(select_siblings(BLOCK, TypeScript, r2).is_none());

    let rs = "impl S {\n    fn a() {}\n    fn b() {}\n}\n";
    let at = rs.find("fn b").unwrap() + 4;
    let r = select_siblings(rs, Rust, at..at).unwrap();
    assert_eq!(&rs[r], "fn a() {}\n    fn b() {}");
}

#[test]
fn duplicate_statement_and_selection() {
    let at = BLOCK.find("b(1)").unwrap() + 2;
    let e = duplicate_statement(BLOCK, TypeScript, at..at, at).unwrap();
    let out = apply(BLOCK, &e);
    assert_eq!(out, "function f() {\n  a();\n  b(1);\n  b(1);\n  c();\n}\nfunction g() {}\n");
    assert_eq!(&out[e.cursor..e.cursor + 2], "1)");
    assert!(e.cursor > BLOCK.find("c()").unwrap() - 12);
    let r = BLOCK.find("a();").unwrap()..BLOCK.find("b(1);").unwrap() + 5;
    let e = duplicate_statement(BLOCK, TypeScript, r.clone(), r.end).unwrap();
    assert_eq!(apply(BLOCK, &e), "function f() {\n  a();\n  b(1);\n  a();\n  b(1);\n  c();\n}\nfunction g() {}\n");

    let rs = "fn f() {\n    let a = 1;\n}\n";
    let at = rs.find("let").unwrap();
    let e = duplicate_statement(rs, Rust, at..at, at).unwrap();
    assert_eq!(apply(rs, &e), "fn f() {\n    let a = 1;\n    let a = 1;\n}\n");
    assert_eq!(e.cursor, rs.find("let").unwrap() + "let a = 1;\n    ".len());
}

#[test]
fn ts_extract_loop_carried_assignment_is_returned() {
    let src = "function f() {\n  let i = 0;\n  while (i < 5) {\n    work();\n    i++;\n  }\n}\n";
    let x = extract_function(src, TypeScript, sel(src, "i++;", "i++;")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.contains("function extracted(i) {\n  i++;\n  return i;\n}"), "{out}");
    assert!(out.contains("    i = extracted(i);\n"), "{out}");
}

#[test]
fn rust_extract_loop_carried_assignment_is_returned() {
    let src = "fn f() {\n    let mut n: u32 = 0;\n    loop {\n        if n > 3 {\n            break;\n        }\n        n += 1;\n    }\n}\n";
    let x = extract_function(src, Rust, sel(src, "n += 1;", "n += 1;")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.contains("fn extracted(mut n: u32) -> u32 {\n    n += 1;\n    n\n}"), "{out}");
    assert!(out.contains("        n = extracted(n);\n"), "{out}");
}

#[test]
fn ts_extract_keeps_template_literal_lines() {
    let src = "function f(a: number) {\n  if (a) {\n    const s = `x\n  keep ${a}\n y`;\n    log(s);\n  }\n}\n";
    let x = extract_function(src, TypeScript, sel(src, "const s", "`;")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.contains("`x\n  keep ${a}\n y`;"), "{out}");
}

#[test]
fn rust_extract_refuses_unknown_types_and_moves() {
    let src = "fn f(v: Vec<u32>) {\n    v.push(1);\n    g();\n}\n";
    let e = extract_function(src, Rust, sel(src, "v.push(1);", "v.push(1);")).unwrap_err();
    assert!(e.contains("Copy"), "{e}");
    let src = "fn f() {\n    let n = 1;\n    g(n);\n}\n";
    let e = extract_function(src, Rust, sel(src, "g(n);", "g(n);")).unwrap_err();
    assert!(e.contains("annotate `n`"), "{e}");
    let src = "fn f() {\n    let n: u32 = 1;\n    let mut y = n;\n    y += 1;\n    g(y);\n}\n";
    let e = extract_function(src, Rust, sel(src, "let mut y = n;", "y += 1;")).unwrap_err();
    assert!(e.contains("annotate `y`"), "{e}");
}

#[test]
fn rust_extract_carries_generics_and_where_clause() {
    let src = "fn f<T>(x: T, n: u32) where T: Clone {\n    g(x);\n    h(n);\n}\n";
    let x = extract_function(src, Rust, sel(src, "h(n);", "h(n);")).unwrap();
    assert!(!apply(src, &x.edit).contains("<T>(n"), "unrelated generics not carried");
    let src = "fn f<T>(x: &T, n: u32) where T: Clone {\n    g(x);\n    h(n);\n}\n";
    let x = extract_function(src, Rust, sel(src, "g(x);", "g(x);")).unwrap();
    let out = apply(src, &x.edit);
    assert!(out.contains("fn extracted<T>(x: &T) where T: Clone {\n    g(x);\n}"), "{out}");
}

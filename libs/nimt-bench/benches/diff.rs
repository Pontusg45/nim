use criterion::{black_box, criterion_group, criterion_main, Criterion};
use nimt_core::Language;
use nimt_core::parser::parse;
use nimt_diff::diff;
use similar::TextDiff;

fn diff_benchmarks(c: &mut Criterion) {
    let large_source = nimt_bench::generate_typescript(800, 20);
    let large_ast = parse(&large_source, Language::TypeScript).unwrap();

    let (source_1pct, modified_1pct) = nimt_bench::generate_with_modifications(800, 20, 1);
    let ast_1pct_old = parse(&source_1pct, Language::TypeScript).unwrap();
    let ast_1pct_new = parse(&modified_1pct, Language::TypeScript).unwrap();

    let (source_10pct, modified_10pct) = nimt_bench::generate_with_modifications(800, 20, 10);
    let ast_10pct_old = parse(&source_10pct, Language::TypeScript).unwrap();
    let ast_10pct_new = parse(&modified_10pct, Language::TypeScript).unwrap();

    let (source_50pct, modified_50pct) = nimt_bench::generate_with_modifications(800, 20, 50);
    let ast_50pct_old = parse(&source_50pct, Language::TypeScript).unwrap();
    let ast_50pct_new = parse(&modified_50pct, Language::TypeScript).unwrap();

    let mut group = c.benchmark_group("diff");

    group.bench_function("identical", |b| {
        b.iter(|| diff(black_box(&large_ast), black_box(&large_ast)));
    });

    group.bench_function("1pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_1pct_old), black_box(&ast_1pct_new)));
    });

    group.bench_function("10pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_10pct_old), black_box(&ast_10pct_new)));
    });

    group.bench_function("50pct_changes", |b| {
        b.iter(|| diff(black_box(&ast_50pct_old), black_box(&ast_50pct_new)));
    });

    group.finish();

    let small_source = include_str!("../../../fixtures/sample.ts");
    let small_modified = include_str!("../../../fixtures/sample_modified.ts");

    let mut baseline_group = c.benchmark_group("baseline_textdiff");

    baseline_group.bench_function("small", |b| {
        b.iter(|| {
            TextDiff::from_lines(black_box(small_source), black_box(small_modified))
                .ratio()
        });
    });

    baseline_group.bench_function("large", |b| {
        b.iter(|| {
            TextDiff::from_lines(black_box(&source_10pct), black_box(&modified_10pct))
                .ratio()
        });
    });

    baseline_group.finish();
}

criterion_group!(benches, diff_benchmarks);
criterion_main!(benches);

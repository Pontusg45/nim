use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion};
use nimt_core::format::LANG_TYPESCRIPT;
use nimt_core::parser::parse;

fn parse_benchmarks(c: &mut Criterion) {
    let small = include_str!("../../../fixtures/sample.ts");

    let medium = nimt_bench::generate_typescript(80, 10);
    let medium_lines = nimt_bench::approximate_line_count(80, 10);

    let large = nimt_bench::generate_typescript(800, 20);
    let large_lines = nimt_bench::approximate_line_count(800, 20);

    let mut group = c.benchmark_group("parse");

    group.bench_function("small", |b| {
        b.iter(|| parse(black_box(small), LANG_TYPESCRIPT).unwrap());
    });

    group.bench_with_input(
        BenchmarkId::new("medium", format!("~{medium_lines} lines")),
        &medium,
        |b, source| {
            b.iter(|| parse(black_box(source), LANG_TYPESCRIPT).unwrap());
        },
    );

    group.bench_with_input(
        BenchmarkId::new("large", format!("~{large_lines} lines")),
        &large,
        |b, source| {
            b.iter(|| parse(black_box(source), LANG_TYPESCRIPT).unwrap());
        },
    );

    group.finish();
}

criterion_group!(benches, parse_benchmarks);
criterion_main!(benches);

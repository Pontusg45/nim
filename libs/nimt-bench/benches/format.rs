use criterion::{black_box, criterion_group, criterion_main, Criterion};
use nimt_core::format::AstFile;
use nimt_core::Language;
use nimt_core::parser::parse;

fn format_benchmarks(c: &mut Criterion) {
    let large_source = nimt_bench::generate_typescript(800, 20);
    let ast = parse(&large_source, Language::TypeScript).unwrap();

    let mut serialized = Vec::new();
    ast.write_to(&mut serialized).unwrap();

    let mut group = c.benchmark_group("format");

    group.bench_function("write_to", |b| {
        b.iter(|| {
            let mut buf = Vec::with_capacity(serialized.len());
            black_box(&ast).write_to(&mut buf).unwrap();
            buf
        });
    });

    group.bench_function("read_from", |b| {
        b.iter(|| {
            AstFile::read_from(&mut black_box(serialized.as_slice())).unwrap()
        });
    });

    group.bench_function("roundtrip", |b| {
        b.iter(|| {
            let mut buf = Vec::with_capacity(serialized.len());
            black_box(&ast).write_to(&mut buf).unwrap();
            AstFile::read_from(&mut buf.as_slice()).unwrap()
        });
    });

    group.finish();
}

criterion_group!(benches, format_benchmarks);
criterion_main!(benches);

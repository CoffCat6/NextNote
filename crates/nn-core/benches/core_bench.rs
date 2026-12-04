//! nn-core 纯逻辑性能基准：Rope 行/列换算、大纲提取。

use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use nn_core::TextDocument;

fn rust_text(target_bytes: usize) -> String {
    let mut out = String::with_capacity(target_bytes);
    let mut index = 0usize;
    while out.len() < target_bytes {
        use std::fmt::Write;
        let _ = writeln!(out, "pub fn item_{index}(a: u32) -> u32 {{");
        let _ = writeln!(out, "    a.wrapping_add({index})");
        let _ = writeln!(out, "}}");
        index += 1;
    }
    out
}

fn nav_bench(c: &mut Criterion) {
    let sizes = [("1MB", 1024 * 1024usize), ("10MB", 10 * 1024 * 1024)];
    let mut group = c.benchmark_group("line_col");
    group.sample_size(30);
    for (label, size) in sizes {
        let text = rust_text(size);
        let doc = TextDocument::new(&text);
        let len = doc.len_bytes();
        let offsets: Vec<usize> = (0..256)
            .map(|i| (len / 256 * i).min(len.saturating_sub(1)))
            .collect();
        group.bench_with_input(
            BenchmarkId::new(label, "line_of_col_of"),
            &offsets,
            |b, offsets| {
                b.iter(|| {
                    let mut acc = 0usize;
                    for &off in offsets {
                        acc = acc.wrapping_add(black_box(doc.line_of(off)));
                        acc = acc.wrapping_add(black_box(doc.col_of(off)));
                    }
                    black_box(acc)
                });
            },
        );
    }
    group.finish();
}

fn outline_bench(c: &mut Criterion) {
    let text = rust_text(1024 * 1024);
    let mut group = c.benchmark_group("outline");
    group.sample_size(20);
    group.bench_function(BenchmarkId::new("rust_symbols", "1MB"), |b| {
        b.iter(|| {
            black_box(nn_core::outline(
                black_box(&text),
                "rust",
                4,
                nn_core::MAX_ITEMS,
            ))
            .len()
        });
    });
    group.finish();
}

criterion_group!(benches, nav_bench, outline_bench);
criterion_main!(benches);

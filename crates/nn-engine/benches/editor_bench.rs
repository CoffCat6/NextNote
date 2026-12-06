//! 编辑引擎纯逻辑性能基准（无 GPUI，headless 可跑）。覆盖大文件光标移动 / 搜索 / 撤销。

use criterion::{BenchmarkId, Criterion, Throughput, black_box, criterion_group, criterion_main};
use nn_core::TextDocument;
use nn_engine::{CommandKind, History, RopeEdit, SearchOptions, cursor, search};

/// 约 `target_bytes` 字节的 Rust 风格文本（每 4 行一个 fn item_N）。
fn rust_text(target_bytes: usize) -> String {
    let mut out = String::with_capacity(target_bytes);
    let mut index = 0usize;
    while out.len() < target_bytes {
        use std::fmt::Write;
        let _ = writeln!(out, "pub fn item_{index}(a: u32, b: String) -> u32 {{");
        let _ = writeln!(out, "    let v = a.wrapping_add({index});");
        let _ = writeln!(out, "    v");
        let _ = writeln!(out, "}}");
        index += 1;
    }
    out
}

fn cursor_right_bench(c: &mut Criterion) {
    let sizes = [
        ("64KB", 64 * 1024usize),
        ("1MB", 1024 * 1024),
        ("10MB", 10 * 1024 * 1024),
    ];
    let mut group = c.benchmark_group("cursor_right");
    group.sample_size(30);
    for (label, size) in sizes {
        let text = rust_text(size);
        let doc = TextDocument::new(&text);
        let len = doc.len_bytes();
        let starts: Vec<usize> = (0..64)
            .map(|i| (len / 64 * i).min(len.saturating_sub(2)))
            .collect();
        group.throughput(Throughput::Bytes((len / starts.len()) as u64));
        group.bench_with_input(BenchmarkId::new(label, "right"), &starts, |b, starts| {
            let doc = TextDocument::new(&text);
            b.iter(|| {
                let mut moved = 0usize;
                for &start in starts {
                    moved = black_box(cursor::right(&doc, start));
                }
                black_box(moved)
            });
        });
    }
    group.finish();
}

fn search_bench(c: &mut Criterion) {
    let sizes = [("1MB", 1024 * 1024usize), ("10MB", 10 * 1024 * 1024)];
    let mut group = c.benchmark_group("search");
    group.sample_size(20);
    for (label, size) in sizes {
        let text = rust_text(size);
        let doc = TextDocument::new(&text);
        group.bench_with_input(BenchmarkId::new(label, "fixed"), &doc, |b, doc| {
            b.iter(|| {
                black_box(search::find_all_with_search(
                    doc,
                    "fn item_",
                    SearchOptions::default(),
                ))
                .len()
            });
        });
        group.bench_with_input(BenchmarkId::new(label, "regex"), &doc, |b, doc| {
            let opts = SearchOptions {
                use_regex: true,
                ..Default::default()
            };
            b.iter(|| {
                black_box(search::find_all_with_search(
                    doc,
                    r"fn item_\d+",
                    opts.clone(),
                ))
                .len()
            });
        });
    }
    group.finish();
}

fn undo_bench(c: &mut Criterion) {
    use criterion::BatchSize;
    let text = rust_text(1024 * 1024);
    let mut group = c.benchmark_group("undo");
    group.sample_size(20);
    group.bench_function(BenchmarkId::new("1000_edits_then_undo", "1MB"), |b| {
        b.iter_batched(
            || {
                let mut doc = TextDocument::new(&text);
                let mut hist = History::new();
                let mut at = doc.len_bytes();
                let mut batch = Vec::with_capacity(1000);
                for _ in 0..1000 {
                    doc.insert(at, "x\n");
                    batch.push(RopeEdit::Insert {
                        at,
                        text: "x\n".to_string(),
                    });
                    at += 2;
                }
                hist.record_batch(batch, CommandKind::Input, std::time::Instant::now());
                (doc, hist)
            },
            |(mut doc, mut hist)| {
                black_box(hist.undo(&mut doc));
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn typing_bench(c: &mut Criterion) {
    // 单次按键（插入一个字符）在 1MB / 10MB 文档上的成本 —— 对应"击键 → 文档变更"。
    let sizes = [("1MB", 1024 * 1024usize), ("10MB", 10 * 1024 * 1024)];
    let mut group = c.benchmark_group("typing_insert_char");
    group.sample_size(40);
    for (label, size) in sizes {
        let text = rust_text(size);
        let offsets: Vec<usize> = (0..64)
            .map(|i| (text.len() / 64 * i).min(text.len()))
            .collect();
        group.bench_with_input(BenchmarkId::new(label, "insert"), &offsets, |b, offsets| {
            b.iter_batched(
                || TextDocument::new(&text),
                |mut doc| {
                    for &off in offsets {
                        doc.insert(off, "x");
                    }
                    black_box(doc.len_bytes())
                },
                criterion::BatchSize::LargeInput,
            );
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    cursor_right_bench,
    search_bench,
    undo_bench,
    typing_bench
);
criterion_main!(benches);

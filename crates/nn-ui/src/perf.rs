//! 轻量性能埋点（默认关闭，`NN_PERF=1` 开启，仅向 stderr 输出，不落盘、不上报）。
//!
//! 记录三类指标：
//! * 冷启动：进程启动 → 首个 Root 帧渲染完成（[`record_startup_if_first`]）；
//! * 每帧绘制：`EditorElement::paint` 的耗时（[`PaintTimer`]）；
//! * 编辑 → 重绘延迟：`invalidate_from_edit_log` 打点（[`mark_edit`]）到下一帧绘制。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();
static STARTUP_US: OnceLock<u64> = OnceLock::new();

static FRAMES: AtomicU64 = AtomicU64::new(0);
static PAINT_TOTAL_US: AtomicU64 = AtomicU64::new(0);
static PAINT_MAX_US: AtomicU64 = AtomicU64::new(0);
static EDIT_MARK_US: AtomicU64 = AtomicU64::new(0);
static INPUT_LAST_US: AtomicU64 = AtomicU64::new(0);
static INPUT_MAX_US: AtomicU64 = AtomicU64::new(0);

/// 在 `main` 最早期调用一次：设基准时刻并解析开关。
pub fn init() {
    START.get_or_init(Instant::now);
    let _ = enabled();
}

pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("NN_PERF").is_some())
}

fn now_us() -> u64 {
    START
        .get()
        .map(|start| start.elapsed().as_micros() as u64)
        .unwrap_or(0)
}

/// 首个 Root 帧渲染完成时调用（幂等，仅记录一次）。
pub fn record_startup_if_first() {
    if enabled() {
        let _ = STARTUP_US.set(now_us());
    }
}

/// 文档编辑后打点，作为「编辑 → 重绘」延迟的起点（下一次绘制时结算）。
pub fn mark_edit() {
    if enabled() {
        EDIT_MARK_US.store(now_us().max(1), Ordering::Relaxed);
    }
}

fn record_paint(dur: Duration) {
    if !enabled() {
        return;
    }
    let us = dur.as_micros() as u64;
    FRAMES.fetch_add(1, Ordering::Relaxed);
    PAINT_TOTAL_US.fetch_add(us, Ordering::Relaxed);
    PAINT_MAX_US.fetch_max(us, Ordering::Relaxed);
    // 若上一次编辑尚未结算，则本帧即为其重绘结果 → 记录延迟。
    let mark = EDIT_MARK_US.swap(0, Ordering::Relaxed);
    if mark != 0 {
        let now = now_us();
        if now >= mark {
            let delta = now - mark;
            INPUT_LAST_US.store(delta, Ordering::Relaxed);
            INPUT_MAX_US.fetch_max(delta, Ordering::Relaxed);
        }
    }
}

/// 作用域计时器：构造于绘制开始，Drop 时记录本次绘制耗时（含提前 return）。
pub struct PaintTimer(Option<Instant>);

impl PaintTimer {
    pub fn new() -> Self {
        PaintTimer(enabled().then(Instant::now))
    }
}

impl Default for PaintTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PaintTimer {
    fn drop(&mut self) {
        if let Some(start) = self.0 {
            record_paint(start.elapsed());
        }
    }
}

/// 打印一行汇总（关窗 / 自测结束时调用）。
pub fn report(tag: &str) {
    if !enabled() {
        return;
    }
    let frames = FRAMES.load(Ordering::Relaxed);
    let total = PAINT_TOTAL_US.load(Ordering::Relaxed);
    let avg = total / frames.max(1);
    eprintln!(
        "[NN_PERF] {tag}: startup={}us frames={frames} paint_avg={avg}us paint_max={}us edit_to_repaint_last={}us max={}us",
        STARTUP_US.get().copied().unwrap_or(0),
        PAINT_MAX_US.load(Ordering::Relaxed),
        INPUT_LAST_US.load(Ordering::Relaxed),
        INPUT_MAX_US.load(Ordering::Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_timer_is_noop_when_disabled() {
        // 未开启时计时器不记录；report 也不 panic。
        let _timer = PaintTimer::new();
        report("test-disabled");
        assert_eq!(FRAMES.load(Ordering::Relaxed), 0);
    }
}

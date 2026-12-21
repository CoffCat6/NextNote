//! 真实窗口自测：headless 测试覆盖不到「窗口真的把输入处理器挂上了」这一步。
//!
//! `NN_SELFTEST=<报告路径>` 启动：首帧绘制后在真实 Wayland / X11 窗口里派发
//! 按键序列，逐项断言并写出报告，然后退出。

use super::*;
use gpui::{Focusable, Keystroke, WindowHandle, point, px};

struct Probe {
    name: &'static str,
    pass: bool,
    detail: String,
}

pub(super) fn run(
    window: WindowHandle<Root>,
    root_entity: Entity<Root>,
    report_path: String,
    cx: &mut App,
) {
    let editor = window
        .update(cx, |root, _, _| root.active_editor())
        .unwrap()
        .expect("启动后至少有一个标签");
    // 探针分三次独立的 update 运行（用 background timer 分隔）：
    // 编辑器事件（Changed / Save）在每次 update 结束时才派发到 app 层，
    // 依赖其副作用（恢复快照 / 写盘）的断言必须放到后续 update。
    //   阶段 1：交互探针 + 关联测试路径并编辑
    //   阶段 2：断言恢复快照已写 → Ctrl+S
    //   阶段 3：断言磁盘内容 / 脏标记 / 快照清除 → 汇总报告
    let test_path =
        std::env::temp_dir().join(format!("nn-selftest-save-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&test_path);
    // 快捷键保存探针：焦点在查找框里时 Ctrl+S 也必须保存
    let shortcut_path =
        std::env::temp_dir().join(format!("nn-selftest-shortcut-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&shortcut_path);
    let qo_dir = std::env::temp_dir().join(format!("nn-quickopen-{}", std::process::id()));
    let alpha = qo_dir.join("zzqoalpha.txt");
    let beta = qo_dir.join("zzqobeta.txt");
    cx.spawn(async move |cx| {
        // 首帧必须真实绘制过（paint 阶段注册输入处理器）
        cx.background_executor()
            .timer(std::time::Duration::from_millis(300))
            .await;

        // ---- 阶段 1 ----
        // 用 AnyWindowHandle::update：不 lease 根视图（Root 正被 lease 时
        // 事件订阅闭包里的 root.update 会重入 panic）
        let any: gpui::AnyWindowHandle = window.into();
        let mut probes = any
            .update(cx, |view, window, cx| {
                let root = view.downcast::<Root>().expect("根视图类型为 Root");
                let mut probes = run_probes(window, &editor, &root_entity, cx);
                probes.extend(run_tab_probes(window, &root, cx));
                // 焦点移到查找输入框再按全局 Ctrl+S
                editor.update(cx, |editor, cx| {
                    editor.meta_mut().path = Some(shortcut_path.clone());
                    editor.replace_all_text("快捷键保存\n", cx);
                });
                key(window, "secondary-f", cx);
                probes
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 1a：查找框已渲染并获得焦点，此时按 Ctrl+S 应保存活动标签 ----
        any.update(cx, |_, window, cx| {
                key(window, "secondary-s", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 1b：快捷键保存已落盘；再准备原子保存探针（换路径会改变
        // 未派发事件的写入目标，必须放到下一个 update）----
        let shortcut_saved = any
            .update(cx, |_, window, cx| {
                let saved = std::fs::read_to_string(&shortcut_path)
                    .ok()
                    .is_some_and(|text| text == "快捷键保存\n");
                editor.update(cx, |editor, cx| {
                    editor.meta_mut().path = Some(test_path.clone());
                    editor.replace_all_text("保存测试 saved\n", cx);
                });
                // 关掉查找面板、把焦点还给编辑器，供后续阶段使用
                editor.read(cx).focus(window);
                key(window, "escape", cx);
                saved
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 1c：设置面板分类切换 + 可滚动内容渲染（真实窗口不 panic）----
        let mut settings_opened = false;
        any.update(cx, |view, window, cx| {
            let root = view.downcast::<Root>().expect("根视图类型为 Root");
            root.update(cx, |root, cx| {
                root.settings_category = crate::settings_ui::SettingsCategory::Visual;
                root.open_settings(window, cx);
            });
        })
        .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(60))
            .await;
        any.update(cx, |view, _window, cx| {
            let root = view.downcast::<Root>().expect("根视图类型为 Root");
            settings_opened = root.read(cx).settings_is_open();
            root.update(cx, |root, cx| {
                root.settings_category = crate::settings_ui::SettingsCategory::Saving;
                cx.notify();
            });
        })
        .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(60))
            .await;
        any.update(cx, |view, _window, cx| {
            let root = view.downcast::<Root>().expect("根视图类型为 Root");
            root.update(cx, |root, cx| {
                root.settings_category = crate::settings_ui::SettingsCategory::Editor;
                cx.notify();
            });
        })
        .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(60))
            .await;
        any.update(cx, |view, window, cx| {
            let root = view.downcast::<Root>().expect("根视图类型为 Root");
            let still_open = root.read(cx).settings_is_open();
            let category = root.read(cx).settings_category;
            root.update(cx, |root, cx| root.close_settings(window, cx));
            let closed = !root.read(cx).settings_is_open();
            probes.push(Probe {
                name: "设置面板分类导航 / 滚动渲染",
                pass: settings_opened && still_open && closed,
                detail: format!(
                    "opened={settings_opened} still_open={still_open} closed={closed} category={category:?}"
                ),
            });
        })
        .unwrap();

        // ---- 阶段 2 ----
        any.update(cx, |_, window, cx| {
                probes.push(Probe {
                    name: "焦点在查找框时 Ctrl+S 仍保存",
                    pass: shortcut_saved,
                    detail: format!("saved={shortcut_saved}"),
                });
                let recovery_meta = nextnote::storage::load_recovery_docs()
                    .into_iter()
                    .find(|doc| doc.path.as_deref() == Some(test_path.as_path()))
                    .map(|doc| (doc.encoding, doc.eol));
                let recovery_with_path = recovery_meta.is_some();
                let recovery_meta_ok = recovery_meta
                    .as_ref()
                    .is_some_and(|(encoding, eol)| {
                        encoding.as_deref() == Some("utf-8") && eol.as_deref() == Some("lf")
                    });
                probes.push(Probe {
                    name: "编辑写崩溃恢复快照（带路径 + 编码 / 换行）",
                    pass: recovery_with_path && recovery_meta_ok,
                    detail: format!(
                        "recovery_with_path={recovery_with_path} meta={recovery_meta:?}"
                    ),
                });
                key(window, "secondary-s", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 3 ----
        any.update(cx, |view, window, cx| {
                let root = view.downcast::<Root>().expect("根视图类型为 Root");
                let on_disk = std::fs::read_to_string(&test_path).ok();
                let dirty = editor.read(cx).is_dirty();
                let recovery_after = nextnote::storage::load_recovery_docs()
                    .iter()
                    .any(|doc| doc.path.as_deref() == Some(test_path.as_path()));
                let tmp_leftover = std::fs::read_dir(test_path.parent().unwrap())
                    .map(|rd| {
                        rd.filter_map(Result::ok)
                            .any(|e| e.file_name().to_string_lossy().contains("nextnote-tmp"))
                    })
                    .unwrap_or(false);
                probes.push(Probe {
                    name: "Ctrl+S 原子保存",
                    pass: on_disk.as_deref() == Some("保存测试 saved\n")
                        && !dirty
                        && !recovery_after
                        && !tmp_leftover,
                    detail: format!(
                        "disk={on_disk:?} dirty={dirty} recovery_after={recovery_after} tmp_leftover={tmp_leftover}"
                    ),
                });
                // 外部修改：本地脏 → 冲突面板；选择重新加载后内容应变为磁盘版本
                editor.update(cx, |editor, cx| {
                    editor.replace_all_text("本地未保存内容\n", cx)
                });
                std::fs::write(&test_path, "外部修改\n").unwrap();
                root.update(cx, |root, cx| root.check_external_changes(false, cx));
                let detected = root.read(cx).conflict_count();
                root.update(cx, |root, cx| {
                    root.resolve_all_conflicts(ConflictAction::Reload, cx)
                });
                let (text, dirty, remaining) = {
                    let e = editor.read(cx);
                    (e.text(), e.is_dirty(), root.read(cx).conflict_count())
                };
                probes.push(Probe {
                    name: "外部修改检测 → 重新加载",
                    pass: detected == 1 && text == "外部修改\n" && !dirty && remaining == 0,
                    detail: format!(
                        "detected={detected} text={text:?} dirty={dirty} remaining={remaining}"
                    ),
                });

                // 保留本地：内容不变，冲突清空，仍为脏
                editor.update(cx, |editor, cx| {
                    editor.replace_all_text("保留本地的内容\n", cx)
                });
                std::fs::write(&test_path, "第二次外部修改\n").unwrap();
                root.update(cx, |root, cx| root.check_external_changes(false, cx));
                let detected = root.read(cx).conflict_count();
                root.update(cx, |root, cx| {
                    root.resolve_all_conflicts(ConflictAction::KeepLocal, cx)
                });
                let (text, dirty, remaining) = {
                    let e = editor.read(cx);
                    (e.text(), e.is_dirty(), root.read(cx).conflict_count())
                };
                probes.push(Probe {
                    name: "外部修改冲突 → 保留本地",
                    pass: detected == 1 && text == "保留本地的内容\n" && dirty && remaining == 0,
                    detail: format!(
                        "detected={detected} text={text:?} dirty={dirty} remaining={remaining}"
                    ),
                });

                // 外部删除：脏标签进冲突面板；「保存回磁盘」重建文件并清脏
                editor.update(cx, |editor, cx| {
                    editor.replace_all_text("重建的内容\n", cx)
                });
                std::fs::remove_file(&test_path).unwrap();
                root.update(cx, |root, cx| root.check_external_changes(false, cx));
                let deleted_detected = root.read(cx).conflict_count();
                root.update(cx, |root, cx| {
                    root.resolve_all_conflicts(ConflictAction::Recreate, cx)
                });
                let recreated = std::fs::read_to_string(&test_path)
                    .ok()
                    .is_some_and(|text| text == "重建的内容\n");
                let (recreate_dirty, recreate_remaining) = {
                    let e = editor.read(cx);
                    (e.is_dirty(), root.read(cx).conflict_count())
                };
                probes.push(Probe {
                    name: "外部删除 → 保存回磁盘重建",
                    pass: deleted_detected == 1
                        && recreated
                        && !recreate_dirty
                        && recreate_remaining == 0,
                    detail: format!(
                        "detected={deleted_detected} recreated={recreated} dirty={recreate_dirty} remaining={recreate_remaining}"
                    ),
                });

                // 外部删除：干净标签直接关闭；「关闭标签」丢弃内容
                std::fs::remove_file(&test_path).unwrap();
                root.update(cx, |root, cx| root.check_external_changes(false, cx));
                let clean_deleted = root.read(cx).conflict_count();
                root.update(cx, |root, cx| {
                    root.resolve_all_conflicts(ConflictAction::Drop, cx)
                });
                let dropped = !test_path.exists() && root.read(cx).conflict_count() == 0;
                probes.push(Probe {
                    name: "外部删除 → 关闭标签",
                    pass: clean_deleted == 1 && dropped,
                    detail: format!("detected={clean_deleted} dropped={dropped}"),
                });

                // 收尾：重建文件供后续阶段（快照 / 保存）使用。
                // Drop 会关闭原标签并新建未命名标签；把焦点移过去供后续探针。
                std::fs::write(&test_path, "外部修改\n").unwrap();
                let editor = root.read(cx).active_editor().expect("Drop 后有新标签");
                editor.read(cx).focus(window);

                // 代码折叠：光标在可折叠起始行，折叠 / 展开
                editor.update(cx, |editor, cx| {
                    editor.replace_all_text("root:\n  a\n  b\nafter\n", cx)
                });
                editor.update(cx, |editor, cx| editor.set_cursor_for_test(0, cx));
                key(window, "secondary-shift-bracketleft", cx);
                let folded = editor.read(cx).fold_state();
                key(window, "secondary-shift-bracketright", cx);
                let unfolded = editor.read(cx).fold_state();
                probes.push(Probe {
                    name: "代码折叠（折叠 / 展开）",
                    pass: folded == (1, 2) && unfolded == (0, 0),
                    detail: format!("folded={folded:?} unfolded={unfolded:?}"),
                });

                // 编码切换：GBK 文件按指定编码重新加载
                let gbk_path = qo_dir.join("zzgbk.txt");
                std::fs::create_dir_all(&qo_dir).unwrap();
                std::fs::write(&gbk_path, [0xD6, 0xD0, 0xCE, 0xC4, 0xC4, 0xDA, 0xC8, 0xDD]).unwrap();
                root.update(cx, |root, cx| root.open_path(gbk_path.clone(), cx));
                let tab_id = root.read(cx).tabs.active_item().map(|tab| tab.id).unwrap();
                let selected = nn_core::EncodingId::PICKER
                    .iter()
                    .position(|encoding| *encoding == nn_core::EncodingId::Gbk)
                    .unwrap();
                let applied = root.update(cx, |root, cx| {
                    root.encoding_picker = Some(
                        encoding_picker::EncodingPickerState::new(tab_id, selected),
                    );
                    encoding_picker::apply(root, true, cx)
                });
                let (gbk_text, gbk_encoding) = {
                    let editor = root.read(cx).active_editor().unwrap();
                    let e = editor.read(cx);
                    (e.text(), e.encoding())
                };
                root.update(cx, |root, cx| root.focus_active(window, cx));
                probes.push(Probe {
                    name: "按编码重新加载（GBK）",
                    pass: applied
                        && gbk_text == "中文内容"
                        && gbk_encoding == nn_core::EncodingId::Gbk,
                    detail: format!(
                        "applied={applied} text={gbk_text:?} encoding={gbk_encoding:?}"
                    ),
                });

                // ---- 阶段 3b：准备快速打开（当前目录放两个可筛选文件）----
                let _ = std::fs::remove_dir_all(&qo_dir);
                std::fs::create_dir_all(&qo_dir).unwrap();
                std::fs::write(&alpha, "alpha\n").unwrap();
                std::fs::write(&beta, "beta\n").unwrap();
                key(window, "secondary-p", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 4：输入过滤 ----
        // cx.emit 是延迟的：过滤事件在本次 update 结束时才派发，
        // 所以逐键拆到不同 update（真实使用中每次按键也是一帧）。
        any.update(cx, |_, window, cx| {
                for ch in ["z", "z", "q", "o"] {
                    key(window, ch, cx);
                }
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(20))
            .await;

        // ---- 阶段 4b：方向键移动选中项 ----
        any.update(cx, |_, window, cx| {
                key(window, "down", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(20))
            .await;

        // ---- 阶段 4c：Enter 打开 ----
        any.update(cx, |_, window, cx| {
                key(window, "enter", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 5：断言快速打开结果并收尾 ----
        let gs_dir = std::env::temp_dir().join(format!("nn-globalsearch-{}", std::process::id()));
        any.update(cx, |view, _, cx| {
                let root = view.downcast::<Root>().expect("根视图类型为 Root");
                let active_path = root
                    .read(cx)
                    .active_editor()
                    .and_then(|editor| editor.read(cx).meta().path.clone());
                let (tabs, _) = root.read(cx).tab_state();
                probes.push(Probe {
                    name: "Ctrl+P 快速打开（过滤 + 方向键 + Enter）",
                    pass: active_path.as_deref() == Some(beta.as_path()) && tabs == 3,
                    detail: format!("active={active_path:?} tabs={tabs}"),
                });

                // ---- 阶段 6：全局搜索（工作区扫描 + 打开结果）----
                let _ = std::fs::remove_dir_all(&gs_dir);
                std::fs::create_dir_all(&gs_dir).unwrap();
                std::fs::write(gs_dir.join("zzgs-one.txt"), "needle here\nplain\n").unwrap();
                std::fs::write(gs_dir.join("zzgs-two.txt"), "nothing\n").unwrap();
                root.update(cx, |root, cx| root.set_workspace_root(gs_dir.clone(), cx));
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 6a：打开全局搜索面板 ----
        any.update(cx, |_, window, cx| {
                key(window, "secondary-shift-f", cx);
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(50))
            .await;

        // ---- 阶段 6b：输入关键字（cx.emit 延迟，逐键拆 update）----
        any.update(cx, |_, window, cx| {
                for ch in ["n", "e", "e", "d", "l", "e"] {
                    key(window, ch, cx);
                }
            })
            .unwrap();
        cx.background_executor()
            .timer(std::time::Duration::from_millis(20))
            .await;

        // ---- 阶段 6c：Enter 执行搜索（后台扫描，轮询等待结果就绪）----
        any.update(cx, |_, window, cx| {
                key(window, "enter", cx);
            })
            .unwrap();
        for _ in 0..100 {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(20))
                .await;
            let ready = any
                .update(cx, |view, _, cx| {
                    view.downcast::<Root>()
                        .map(|root| root.read(cx).global_search_hit_count() > 0)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if ready {
                break;
            }
        }

        // ---- 阶段 6d：Enter 打开选中结果并断言 ----
        any.update(cx, |view, window, cx| {
                let root = view.downcast::<Root>().expect("根视图类型为 Root");
                let hit_count = root.read(cx).global_search_hit_count();
                key(window, "enter", cx);
                let active_path = root
                    .read(cx)
                    .active_editor()
                    .and_then(|editor| editor.read(cx).meta().path.clone());
                let closed = !root.read(cx).global_search_is_open();
                let opened_path = active_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("zzgs-one.txt"));
                probes.push(Probe {
                    name: "Ctrl+Shift+F 全局搜索（搜索 + 打开结果）",
                    pass: hit_count == 1 && closed && opened_path,
                    detail: format!("hits={hit_count} closed={closed} path={active_path:?}"),
                });
                let _ = std::fs::remove_dir_all(&gs_dir);
                write_report(&probes, &report_path);
                // 性能埋点：自测结束输出汇总（NN_PERF 开启时），供 CI / 手动采集。
                nn_ui::perf::report("selftest");
                nextnote::storage::clear_all_recovery();
                let _ = std::fs::remove_file(&test_path);
                let _ = std::fs::remove_file(&shortcut_path);
                let _ = std::fs::remove_dir_all(&qo_dir);
                cx.quit();
            })
            .unwrap();
    })
    .detach();
}

fn write_report(probes: &[Probe], report_path: &str) {
    let report = format!(
        "NextNote 真实窗口自测\n{}\n{}",
        probes
            .iter()
            .map(|p| {
                format!(
                    "[{}] {} —— {}",
                    if p.pass { "PASS" } else { "FAIL" },
                    p.name,
                    p.detail
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        if probes.iter().all(|p| p.pass) {
            "结果：全部通过"
        } else {
            "结果：存在失败项"
        }
    );
    let _ = std::fs::write(report_path, &report);
    println!("{report}");
}

fn text(editor: &Entity<CodeEditor>, cx: &App) -> String {
    editor.read(cx).text()
}

fn key(window: &mut Window, name: &str, cx: &mut App) -> bool {
    window.dispatch_keystroke(Keystroke::parse(name).unwrap(), cx)
}

fn run_probes(
    window: &mut Window,
    editor: &Entity<CodeEditor>,
    root: &Entity<Root>,
    cx: &mut App,
) -> Vec<Probe> {
    let mut probes = Vec::new();
    let mut probe =
        |name: &'static str, pass: bool, detail: String| probes.push(Probe { name, pass, detail });

    // 1) 焦点在编辑器上
    let focused = editor.read(cx).focus_handle(cx).is_focused(window);
    probe("焦点位于编辑器", focused, format!("is_focused={focused}"));

    // 2) 空文档里逐字符输入（含中文）
    for ch in "你好abc".chars() {
        key(window, &ch.to_string(), cx);
    }
    let t = text(editor, cx);
    probe("字符输入（含中文）", t == "你好abc", format!("text={t:?}"));

    // 2b) 括号自动补全 + 空括号整体删除
    for k in ["end", "("] {
        key(window, k, cx);
    }
    let t = text(editor, cx);
    probe("括号自动补全", t == "你好abc()", format!("text={t:?}"));
    key(window, "backspace", cx);
    let t = text(editor, cx);
    probe("空括号整体删除", t == "你好abc", format!("text={t:?}"));

    // 4) Home + Delete
    for k in ["home", "delete"] {
        key(window, k, cx);
    }
    let t = text(editor, cx);
    probe(
        "Home + Delete 删除首字",
        t == "好abc",
        format!("text={t:?}"),
    );

    // 5) End + Backspace
    for k in ["end", "backspace"] {
        key(window, k, cx);
    }
    let t = text(editor, cx);
    probe(
        "End + Backspace 删除末字",
        t == "好ab",
        format!("text={t:?}"),
    );

    // 6) Enter
    key(window, "enter", cx);
    let t = text(editor, cx);
    probe("Enter 换行", t == "好ab\n", format!("text={t:?}"));

    // 7) 撤销 / 重做
    key(window, "secondary-z", cx);
    let undone = text(editor, cx);
    key(window, "secondary-y", cx);
    let redone = text(editor, cx);
    probe(
        "撤销 / 重做",
        undone == "好ab" && redone == "好ab\n",
        format!("undo={undone:?} redo={redone:?}"),
    );

    // 8) 选区输入覆盖：光标 up 回到第 0 行同列（列 0），Shift+Right×2 选中 "好a"
    for k in ["up", "shift-right", "shift-right", "x"] {
        key(window, k, cx);
    }
    let t = text(editor, cx);
    probe("选区输入覆盖", t == "xb\n", format!("text={t:?}"));

    // 9) 自动缩进
    editor.update(cx, |editor, cx| editor.replace_all_text("fn main() {", cx));
    for k in ["end", "enter"] {
        key(window, k, cx);
    }
    let t = text(editor, cx);
    probe(
        "Enter 自动缩进",
        t == "fn main() {\n    ",
        format!("text={t:?}"),
    );

    // 10) 词移动："foo bar baz" End→11，一次 Ctrl+Left 跳过 " baz"→8，再跳 " bar"→4
    editor.update(cx, |editor, cx| editor.replace_all_text("foo bar baz", cx));
    key(window, "end", cx);
    let handled_secondary = key(window, "secondary-left", cx);
    let after_secondary = editor.read(cx).cursor_offset();
    let handled_ctrl = key(window, "ctrl-left", cx);
    let after_ctrl = editor.read(cx).cursor_offset();
    probe(
        "Ctrl+Left 词移动",
        after_secondary == 8 && after_ctrl == 4,
        format!(
            "secondary-left: handled={handled_secondary} offset={after_secondary}; \
             ctrl-left: handled={handled_ctrl} offset={after_ctrl}（期望 8 然后 4）"
        ),
    );

    // 11) 粘贴：Ctrl+V 把剪贴板**当前**内容插到光标处。
    //     Wayland 剪贴板读取走 compositor（数据源可能是别的进程），所以不假设
    //     读回的就是本进程刚写的；只断言"粘贴 == 读取到的剪贴板内容"。
    editor.update(cx, |editor, cx| editor.replace_all_text("hello", cx));
    key(window, "end", cx);
    let clip = cx.read_from_clipboard().and_then(|item| item.text());
    let handled_paste = key(window, "secondary-v", cx);
    let t = text(editor, cx);
    let pass = match &clip {
        Some(clip_text) => handled_paste && t == format!("hello{clip_text}"),
        None => handled_paste && t == "hello",
    };
    let detail_clip: String = clip
        .as_deref()
        .map(|c| {
            format!(
                "{:?}{}",
                c.chars().take(20).collect::<String>(),
                if c.chars().count() > 20 { "…" } else { "" }
            )
        })
        .unwrap_or_else(|| "None".into());
    probe(
        "Ctrl+V 粘贴",
        pass,
        format!(
            "clipboard={detail_clip} paste_handled={handled_paste} text_len={}",
            t.len()
        ),
    );

    // 12) 查找：Ctrl+F 打开面板并定位首个匹配
    editor.update(cx, |editor, cx| {
        editor.replace_all_text("alpha beta alpha", cx)
    });
    key(window, "secondary-f", cx);
    editor.update(cx, |editor, cx| editor.set_search_query("beta", cx));
    let (open, count, sel) = editor.read(cx).search_state();
    probe(
        "Ctrl+F 查找定位",
        open && count == 1 && sel == (6..10),
        format!("open={open} matches={count} selection={sel:?}"),
    );
    // F3 / Shift+F3：循环跳到下 / 上一个匹配
    editor.update(cx, |editor, cx| editor.set_search_query("alpha", cx));
    let first = editor.read(cx).selection();
    key(window, "f3", cx);
    let next = editor.read(cx).selection();
    key(window, "shift-f3", cx);
    let prev = editor.read(cx).selection();
    // 两个匹配（0..5 / 11..16）：F3 必须换到另一个，Shift+F3 回到原处
    let both_matches =
        (first == (0..5) && next == (11..16)) || (first == (11..16) && next == (0..5));
    probe(
        "F3 / Shift+F3 查找导航",
        both_matches && prev == first,
        format!("first={first:?} next={next:?} prev={prev:?}"),
    );

    // Esc 关闭面板（焦点回到编辑器后按 Esc）
    editor.read(cx).focus(window);
    key(window, "escape", cx);
    let open_after = editor.read(cx).search_state().0;
    probe("Esc 关闭查找", !open_after, format!("open={open_after}"));

    // 14) IME 组词 → 提交（真实崩溃曾发生在此：中文输入闪退）
    {
        use gpui::EntityInputHandler;
        editor.update(cx, |editor, cx| editor.replace_all_text("", cx));
        let mut ok = true;
        let mut detail = String::new();
        for draft in ["p", "pu", "put", "puto", "puton", "putong"] {
            editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, draft, None, window, cx);
            });
            let text = editor.read(cx).text();
            if text != draft {
                ok = false;
                detail = format!("组词中 text={text:?} 期望 {draft:?}");
                break;
            }
        }
        if ok {
            editor.update(cx, |editor, cx| {
                editor.replace_text_in_range(None, "普通", window, cx);
            });
            let (text, cursor, len, mark) = editor.read(cx).ime_state();
            ok = text == "普通" && cursor <= len && mark.is_none();
            detail = format!("text={text:?} cursor={cursor} len={len} marked={mark:?}");
        }
        probe("IME 组词 → 提交（中文）", ok, detail);
    }

    // 15) 长文档持续中文输入（曾触发 310 > 306 越界崩溃）
    {
        use gpui::EntityInputHandler;
        let long: String = "前面的内容。".repeat(40);
        editor.update(cx, |editor, cx| editor.replace_all_text(&long, cx));
        // 光标移到末尾
        editor.update(cx, |editor, cx| editor.set_cursor_for_test(long.len(), cx));
        let (_, cursor_before, len_before, _) = editor.read(cx).ime_state();
        for word in ["持续", "输入", "中文", "不能", "崩溃"] {
            editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, word, None, window, cx);
            });
            editor.update(cx, |editor, cx| {
                editor.replace_text_in_range(None, word, window, cx);
            });
        }
        let (text, cursor, len, _) = editor.read(cx).ime_state();
        let ok = text.len() == len_before + "持续输入中文不能崩溃".len() && cursor <= len;
        probe(
            "长文档持续中文输入",
            ok,
            format!(
                "before={cursor_before}/{len_before} after={cursor}/{len} text_len={}",
                text.len()
            ),
        );
    }

    // 16) 高亮缓存不超前于文档
    let (line_count, cached, _) = editor.read(cx).selftest_state();
    probe(
        "高亮缓存不超前于文档",
        cached <= line_count,
        format!("doc_lines={line_count} cached={cached}"),
    );

    // 17) Ctrl+/ 切换行注释（Rust 语法）
    {
        let rust = nn_core::LANGUAGES
            .iter()
            .find(|language| language.id == "rust")
            .expect("Rust 注册表项");
        editor.update(cx, |editor, cx| {
            editor.meta_mut().language = rust;
            editor.replace_all_text("let a = 1;\nlet b = 2;", cx);
            editor.set_cursor_for_test(0, cx);
        });
        key(window, "secondary-a", cx);
        key(window, "secondary-/", cx);
        let commented = text(editor, cx);
        key(window, "secondary-/", cx);
        let restored = text(editor, cx);
        probe(
            "Ctrl+/ 切换行注释",
            commented == "// let a = 1;\n// let b = 2;" && restored == "let a = 1;\nlet b = 2;",
            format!("commented={commented:?} restored={restored:?}"),
        );
    }

    // 17a) 工具箱：JSON 校验 + UUID 生成（输入 / 运行 / 收起）
    {
        editor.update(cx, |editor, cx| {
            editor.replace_all_text("{\"k\": \"v\"}", cx);
            editor.set_cursor_for_test(0, cx);
        });
        root.update(cx, |root, cx| crate::toolbox::open(root, window, cx));
        let toolbox_opened = root.read(cx).toolbox_is_open();
        // 输入框已带编辑器全文；参数输入指定 validate 子命令
        root.update(cx, |root, cx| {
            root.toolbox_set_inputs("{\"k\": \"v\"}", "validate", cx)
        });
        root.update(cx, |root, cx| root.toolbox_run(cx));
        let json_result = root.read(cx).toolbox_output();
        // 切到 UUID：数量 3
        root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Uuid, cx)
        });
        root.update(cx, |root, cx| root.toolbox_set_inputs("v4", "3", cx));
        root.update(cx, |root, cx| root.toolbox_run(cx));
        let uuid_output = root.read(cx).toolbox_output();
        let uuid_count = uuid_output
            .as_ref()
            .map(|text| text.lines().count())
            .unwrap_or(0);
        // 二期工具：颜色 / Cron / YAML 校验
        root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Color, cx);
            root.toolbox_set_inputs("#336699", "", cx);
            root.toolbox_run(cx);
        });
        let color_output = root.read(cx).toolbox_output();
        root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Cron, cx);
            root.toolbox_set_inputs("* * * * *", "2", cx);
            root.toolbox_run(cx);
        });
        let cron_output = root.read(cx).toolbox_output();
        root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Yaml, cx);
            root.toolbox_set_inputs("name: nextnote\nversion: 1\n", "validate", cx);
            root.toolbox_run(cx);
        });
        let yaml_output = root.read(cx).toolbox_output();
        // Base64 专用工具：编码 / 解码
        let (b64_encoded, b64_decoded) = root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Base64, cx);
            root.toolbox_set_inputs("hello", "", cx);
            root.toolbox_run_base64(false, cx);
            let encoded = root.toolbox_output();
            root.toolbox_set_inputs(encoded.as_deref().unwrap_or(""), "", cx);
            root.toolbox_run_base64(true, cx);
            let decoded = root.toolbox_output();
            (encoded, decoded)
        });
        root.update(cx, |root, cx| crate::toolbox::close(root, window, cx));
        let toolbox_closed = !root.read(cx).toolbox_is_open();
        probe(
            "Ctrl+Shift+T 工具箱（JSON / UUID / 颜色 / Cron / YAML / Base64）",
            toolbox_opened
                && json_result
                    .as_deref()
                    .is_some_and(|text| text.contains("格式正确"))
                && uuid_count == 3
                && color_output
                    .as_deref()
                    .is_some_and(|text| text.contains("#336699") && text.contains("hsl(210"))
                && cron_output
                    .as_deref()
                    .is_some_and(|text| text.lines().filter(|l| l.contains('Z')).count() == 2)
                && yaml_output
                    .as_deref()
                    .is_some_and(|text| text.contains("格式正确"))
                && b64_encoded.as_deref() == Some("aGVsbG8=")
                && b64_decoded.as_deref() == Some("hello")
                && toolbox_closed,
            format!(
                "opened={toolbox_opened} json={json_result:?} uuid_count={uuid_count} color={color_output:?} cron={cron_output:?} yaml={yaml_output:?} b64e={b64_encoded:?} b64d={b64_decoded:?} closed={toolbox_closed}"
            ),
        );
        editor.update(cx, |editor, cx| {
            editor.set_cursor_for_test(0, cx);
        });
    }

    // 17a2) 工具箱正则跳转 + YAML 错误定位
    {
        root.update(cx, |root, cx| crate::toolbox::open(root, window, cx));
        let (first_match, second_match, regex_count) = root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Regex, cx);
            root.toolbox_set_inputs("foo bar foo baz foo", "foo", cx);
            root.toolbox_run(cx);
            let count = root
                .toolbox
                .as_ref()
                .map(|state| state.regex_matches.len())
                .unwrap_or(0);
            root.toolbox_regex_first(window, cx);
            let first = root
                .toolbox
                .as_ref()
                .map(|state| state.input.read(cx).selection_text());
            root.toolbox_regex_next(window, cx);
            let second = root
                .toolbox
                .as_ref()
                .map(|state| state.input.read(cx).selection_text());
            (first, second, count)
        });

        root.update(cx, |root, cx| {
            root.toolbox_select_kind(crate::toolbox::ToolKind::Yaml, cx);
            root.toolbox_set_inputs("name: [unclosed\n", "validate", cx);
            root.toolbox_run(cx);
        });
        let yaml_detail = root.read(cx).toolbox_output();
        root.update(cx, |root, cx| crate::toolbox::close(root, window, cx));
        probe(
            "工具箱正则跳转 / YAML 错误定位",
            first_match.as_deref() == Some("foo")
                && second_match.as_deref() == Some("foo")
                && yaml_detail
                    .as_deref()
                    .is_some_and(|text| text.contains("第") && text.contains('^')),
            format!(
                "first={first_match:?} second={second_match:?} count={regex_count} yaml={yaml_detail:?}"
            ),
        );
    }

    // 17b) 多光标：Ctrl+Alt+↓ 加光标后输入落到所有行
    {
        editor.update(cx, |editor, cx| {
            editor.replace_all_text("11\n22\n33", cx);
            editor.set_cursor_for_test(0, cx);
        });
        key(window, "secondary-alt-down", cx);
        key(window, "secondary-alt-down", cx);
        let cursors = editor.read(cx).extra_cursor_count();
        key(window, "x", cx);
        let text = editor.read(cx).text();
        key(window, "escape", cx);
        let collapsed = editor.read(cx).extra_cursor_count();
        key(window, "secondary-z", cx);
        let undone = editor.read(cx).text();
        probe(
            "多光标输入 / Esc 收起 / 一次撤销",
            cursors == 2 && text == "x11\nx22\nx33" && collapsed == 0 && undone == "11\n22\n33",
            format!("cursors={cursors} text={text:?} collapsed={collapsed} undone={undone:?}"),
        );
    }

    // 18) Ctrl+G 跳转到行
    {
        editor.update(cx, |editor, cx| {
            editor.replace_all_text("one\ntwo\nthree", cx);
            editor.set_cursor_for_test(0, cx);
        });
        key(window, "secondary-g", cx);
        key(window, "secondary-a", cx);
        key(window, "3", cx);
        key(window, "enter", cx);
        let line = editor.read(cx).line_col().0;
        probe("Ctrl+G 跳转到行", line == 3, format!("line={line}"));
        // 后续多标签探针假定光标在文末（输入 x 追加到末尾）
        let end = editor.read(cx).text().len();
        editor.update(cx, |editor, cx| editor.set_cursor_for_test(end, cx));
    }

    // 19) 新增编辑命令（真实窗口链路）：块注释 / 合并行 / 状态栏字数
    {
        editor.update(cx, |editor, cx| {
            editor.replace_all_text("let x = 1;", cx);
            editor.set_cursor_for_test(0, cx);
        });
        key(window, "secondary-shift-/", cx);
        let wrapped = text(editor, cx);
        key(window, "secondary-shift-/", cx);
        let unwrapped = text(editor, cx);

        editor.update(cx, |editor, cx| {
            editor.replace_all_text("one\ntwo", cx);
            editor.set_cursor_for_test(0, cx);
        });
        key(window, "secondary-j", cx);
        let joined = text(editor, cx);
        let words = editor.read(cx).status_snapshot().words;
        probe(
            "块注释切换 / 合并行 / 状态栏字数",
            wrapped == "/*let x = 1;*/"
                && unwrapped == "let x = 1;"
                && joined == "one two"
                && words == 2,
            format!("wrapped={wrapped:?} unwrapped={unwrapped:?} joined={joined:?} words={words}"),
        );
    }

    // 20) 只读模式：真实按键输入被拦下，且状态栏可读（is_read_only 为真）
    {
        editor.update(cx, |editor, cx| {
            editor.replace_all_text("keep", cx);
            editor.set_cursor_for_test(4, cx);
            editor.set_read_only(true, cx);
        });
        key(window, "z", cx);
        let readonly_text = text(editor, cx);
        let readonly_flag = editor.read(cx).is_read_only();
        editor.update(cx, |editor, cx| editor.set_read_only(false, cx));
        key(window, "z", cx);
        let after_unlock = text(editor, cx);
        probe(
            "只读模式拦截输入",
            readonly_flag && readonly_text == "keep" && after_unlock == "keepz",
            format!("readonly={readonly_flag} text={readonly_text:?} unlocked={after_unlock:?}"),
        );
    }

    probes
}

/// 多标签探针：新建 → 独立编辑 → 切回 → 关闭。
///
/// 覆盖 headless 测不到的一环：标签切换后**按键是否落到新活动编辑器的输入
/// 处理器**（Gpui 的输入处理器只在 paint 后注册，切标签后若不重新聚焦就会
/// "看着有光标但打不进字"）。
fn run_tab_probes(window: &mut Window, root: &Entity<Root>, cx: &mut App) -> Vec<Probe> {
    let mut probes = Vec::new();
    let mut probe =
        |name: &'static str, pass: bool, detail: String| probes.push(Probe { name, pass, detail });

    let first = root.read(cx).active_editor().expect("启动标签");
    let first_text = text(&first, cx);

    // 1) Ctrl+N：新标签出现并激活
    key(window, "secondary-n", cx);
    let (count, active) = root.read(cx).tab_state();
    let second = root.read(cx).active_editor().expect("新标签");
    probe(
        "Ctrl+N 新建标签并激活",
        count == 2 && active == 1 && second != first,
        format!("tabs={count} active={active} distinct={}", second != first),
    );

    // 2) 新标签里输入不污染旧标签（证明焦点真的换到了新编辑器）
    for ch in ["a", "b", "c"] {
        key(window, ch, cx);
    }
    let typed = text(&second, cx);
    let first_after = text(&first, cx);
    probe(
        "新标签独立编辑",
        typed == "abc" && first_after == first_text,
        format!("new={typed:?} old_changed={}", first_after != first_text),
    );

    // 3) Ctrl+Shift+Tab 切回旧标签，输入落到旧标签
    key(window, "secondary-shift-tab", cx);
    let (count, active) = root.read(cx).tab_state();
    let focused_first = first.read(cx).focus_handle(cx).is_focused(window);
    key(window, "x", cx);
    let old_now = text(&first, cx);
    let new_now = text(&second, cx);
    probe(
        "切回标签后输入落到原标签",
        count == 2
            && active == 0
            && focused_first
            && old_now == format!("{first_text}x")
            && new_now == "abc",
        format!(
            "tabs={count} active={active} focused={focused_first} old={:?} new={:?}",
            old_now, new_now
        ),
    );

    // 4) Ctrl+, 打开 / 再按关闭设置面板
    key(window, "secondary-comma", cx);
    let opened = root.read(cx).settings_is_open();
    key(window, "secondary-comma", cx);
    let closed = !root.read(cx).settings_is_open();
    probe(
        "Ctrl+, 打开 / 关闭设置面板",
        opened && closed,
        format!("opened={opened} closed_again={closed}"),
    );

    // 4b) Ctrl+B 侧边栏开关
    let sidebar_before = root.read(cx).sidebar_is_open();
    key(window, "secondary-b", cx);
    let sidebar_closed = !root.read(cx).sidebar_is_open();
    key(window, "secondary-b", cx);
    let sidebar_reopened = root.read(cx).sidebar_is_open();
    probe(
        "Ctrl+B 侧边栏开关",
        sidebar_before && sidebar_closed && sidebar_reopened,
        format!("before={sidebar_before} closed={sidebar_closed} reopened={sidebar_reopened}"),
    );

    // 4b2) Ctrl+\\ 分屏：拆出副 pane → 打字落到副 pane → Ctrl+2/Ctrl+1 切焦点 → 再按取消
    {
        let tabs_before = root.read(cx).tab_state().0;
        key(window, "secondary-\\", cx);
        let split_on = root.read(cx).split_is_open();
        let split_id = root.read(cx).split_tab_id();
        // 焦点应在副 pane：打字应落到副 pane 的编辑器
        let split_editor = root.read(cx).split_editor();
        let split_editor_before = split_editor
            .as_ref()
            .map(|editor| editor.read(cx).text())
            .unwrap_or_default();
        key(window, "z", cx);
        let split_editor_after = split_editor
            .as_ref()
            .map(|editor| editor.read(cx).text())
            .unwrap_or_default();
        let typed_into_split = split_editor_after.len() == split_editor_before.len() + 1;

        // Ctrl+1 把焦点切回主 pane，打字落到主 pane，且不污染副 pane
        key(window, "secondary-1", cx);
        let main_text_before = text(&first, cx);
        key(window, "q", cx);
        let main_text_after = text(&first, cx);
        let split_unchanged = split_editor
            .as_ref()
            .map(|editor| editor.read(cx).text())
            .unwrap_or_default()
            == split_editor_after;
        let typed_into_main = main_text_after.len() == main_text_before.len() + 1;

        // 恢复探针自己造成的改动：两个 pane 各撤销一次，避免污染后续用例
        if let Some(editor) = split_editor.as_ref() {
            editor.update(cx, |editor, cx| editor.on_undo_for_test(cx));
        }
        first.update(cx, |editor, cx| editor.on_undo_for_test(cx));

        // 再按一次取消分屏
        key(window, "secondary-\\", cx);
        let split_off = !root.read(cx).split_is_open();
        let tabs_after = root.read(cx).tab_state().0;

        probe(
            "Ctrl+\\ 分屏（拆出 / 独立编辑 / 切焦点 / 取消）",
            split_on
                && split_id.is_some()
                && typed_into_split
                && typed_into_main
                && split_unchanged
                && split_off
                && tabs_before == tabs_after,
            format!(
                "split_on={split_on} split_id={split_id:?} typed_split={typed_into_split} typed_main={typed_into_main} split_kept={split_unchanged} off={split_off}"
            ),
        );
    }
    // 4b3) Ctrl+Shift+O 大纲：切到大纲分区 → 有条目 → 再按切回文件
    {
        // 先确保侧栏打开、处于文件分区
        if !root.read(cx).sidebar_is_open() {
            key(window, "secondary-b", cx);
        }
        let pane_before = root.read(cx).sidebar_pane_index();
        let tab_id_before = root.read(cx).active_tab_id();
        // 自测初始标签是未命名空文档（plain），前面的探针只留下单行文本，
        // 结构大纲提取不到父行；临时写入带缩进层级的文本以验证提取链路。
        let outline_text_saved = text(&first, cx);
        first.update(cx, |editor, cx| {
            editor.replace_all_text("root:\n  child\n    leaf\n", cx)
        });

        key(window, "secondary-shift-o", cx);
        // 大纲在渲染时惰性重算，先画一帧
        let _ = window.draw(cx);
        let pane_outline = root.read(cx).sidebar_pane_index();
        let outline_items = root.read(cx).outline_item_count();

        key(window, "secondary-shift-o", cx);
        first.update(cx, |editor, cx| {
            editor.replace_all_text(&outline_text_saved, cx)
        });
        let pane_back = root.read(cx).sidebar_pane_index();
        let tab_unchanged = root.read(cx).active_tab_id() == tab_id_before;

        probe(
            "Ctrl+Shift+O 大纲（切换分区 / 提取条目 / 切回）",
            pane_before == 0
                && pane_outline == 1
                && outline_items > 0
                && pane_back == 0
                && tab_unchanged,
            format!(
                "before={pane_before} outline={pane_outline} items={outline_items} back={pane_back} tab_same={tab_unchanged}"
            ),
        );
    }
    // 4b4) Ctrl+Shift+\ 上下分屏 + Ctrl+Shift+X 交换窗格
    {
        // 从无分屏状态开始
        if root.read(cx).split_is_open() {
            key(window, "secondary-\\", cx);
        }

        let main_before = root.read(cx).active_tab_id();
        key(window, "secondary-\\", cx);
        let horizontal = root.read(cx).split_axis_index();
        let split_id_after_h = root.read(cx).split_tab_id();

        // 切到上下分屏：应保留两侧标签，只改方向
        key(window, "secondary-shift-|", cx);
        let vertical = root.read(cx).split_axis_index();
        let split_id_after_v = root.read(cx).split_tab_id();
        let layout_kept = split_id_after_h == split_id_after_v;

        // 交换窗格：主 pane 应换成原副 pane 的标签
        key(window, "secondary-shift-x", cx);
        let main_after = root.read(cx).active_tab_id();
        let split_id_after_swap = root.read(cx).split_tab_id();
        let swapped = main_after == split_id_after_v && split_id_after_swap == main_before;

        // 收拾现场：当前方向是 Vertical，再按同方向键才收起
        key(window, "secondary-shift-x", cx);
        key(window, "secondary-shift-|", cx);
        let closed = !root.read(cx).split_is_open();

        probe(
            "分屏方向切换 / 上下分屏 / 交换窗格",
            horizontal == Some(0) && vertical == Some(1) && layout_kept && swapped && closed,
            format!(
                "h={horizontal:?} v={vertical:?} kept={layout_kept} swapped={swapped} closed={closed}"
            ),
        );
    }
    // 4b5) 分屏标签栏：副 pane 有独立标签栏，点击其标签与主 pane 互换
    {
        let closed_before = !root.read(cx).split_is_open();
        // 未分屏时不应有副 pane 标签栏
        let no_strip_when_single = !root.read(cx).split_strip_ready();

        key(window, "secondary-\\", cx);
        let strip_ready = root.read(cx).split_strip_ready();

        let main_before = root.read(cx).active_tab_id();
        let split_before = root.read(cx).split_tab_id();
        // 副 pane 标签栏点击 = swap_panes
        root.update(cx, |root, cx| root.swap_panes(window, cx));
        let swapped = root.read(cx).active_tab_id() == split_before
            && root.read(cx).split_tab_id() == main_before;

        // 交换回来后收起，验证收起后标签栏消失
        root.update(cx, |root, cx| root.swap_panes(window, cx));
        key(window, "secondary-\\", cx);
        let strip_gone = !root.read(cx).split_strip_ready();

        probe(
            "分屏标签栏（独立渲染 / 点击交换 / 收起后消失）",
            closed_before && no_strip_when_single && strip_ready && swapped && strip_gone,
            format!(
                "single={no_strip_when_single} ready={strip_ready} swapped={swapped} gone={strip_gone}"
            ),
        );
    }
    // 4b6) 标签栏策略：左右分屏共用顶部（无需独立），上下分屏用副 pane 自有
    {
        if root.read(cx).split_is_open() {
            key(window, "secondary-\\", cx);
        }
        let none_when_single = !root.read(cx).split_needs_own_strip();

        // 左右分屏：不应需要独立标签栏（共用顶部那条，按比例分段）
        key(window, "secondary-\\", cx);
        let horizontal = root.read(cx).split_axis_index();
        let no_own_strip_h = !root.read(cx).split_needs_own_strip();

        // 切到上下分屏：应需要独立标签栏
        key(window, "secondary-shift-|", cx);
        let vertical = root.read(cx).split_axis_index();
        let own_strip_v = root.read(cx).split_needs_own_strip();

        // 切回左右再收起
        key(window, "secondary-\\", cx);
        let back_h = !root.read(cx).split_needs_own_strip();
        key(window, "secondary-\\", cx);
        let closed = !root.read(cx).split_is_open();

        probe(
            "标签栏策略（左右共用顶部 / 上下用副 pane 自有）",
            none_when_single
                && horizontal == Some(0)
                && no_own_strip_h
                && vertical == Some(1)
                && own_strip_v
                && back_h
                && closed,
            format!(
                "single={none_when_single} h={horizontal:?} no_own_h={no_own_strip_h} v={vertical:?} own_v={own_strip_v} closed={closed}"
            ),
        );
    }
    // 4b7) 缩略图开关（设置 → 编辑器偏好生效）
    {
        let before = root.read(cx).minimap_enabled(cx);
        root.update(cx, |root, cx| {
            root.settings.show_minimap = !before;
            root.apply_settings(cx);
        });
        let after = root.read(cx).minimap_enabled(cx);
        root.update(cx, |root, cx| {
            root.settings.show_minimap = before;
            root.apply_settings(cx);
        });
        let restored = root.read(cx).minimap_enabled(cx);

        probe(
            "缩略图开关（设置 → 编辑器偏好生效）",
            after == !before && restored == before,
            format!("before={before} after={after} restored={restored}"),
        );
    }
    // 4b8) 缩略图实际绘制（开启后画一帧，断言确实画出了线条）
    {
        let was = root.read(cx).minimap_enabled(cx);
        root.update(cx, |root, cx| {
            root.settings.show_minimap = true;
            root.apply_settings(cx);
        });
        // 画一帧让 canvas 的 prepaint/paint 跑起来
        let _ = window.draw(cx);
        let painted = root.read(cx).minimap_painted_lines(cx);
        root.update(cx, |root, cx| {
            root.settings.show_minimap = was;
            root.apply_settings(cx);
        });

        probe(
            "缩略图实际绘制（画布真的画出了线条）",
            painted > 0,
            format!("painted_lines={painted}"),
        );
    }
    // 4c) Ctrl+Shift+E 聚焦侧栏，Esc 把焦点还给编辑器
    key(window, "secondary-shift-e", cx);
    let sidebar_focused = root.read(cx).sidebar_is_focused(window);
    key(window, "down", cx);
    let selected_after_down = root.read(cx).sidebar_selected_name();
    key(window, "up", cx);
    let selected_after_up = root.read(cx).sidebar_selected_name();
    key(window, "escape", cx);
    let editor_refocused = first.read(cx).focus_handle(cx).is_focused(window);
    probe(
        "Ctrl+Shift+E 聚焦侧栏 / 方向键选择 / Esc 回到编辑器",
        sidebar_focused && selected_after_down.is_some() && editor_refocused,
        format!(
            "sidebar_focused={sidebar_focused} down={selected_after_down:?} up={selected_after_up:?} editor_refocused={editor_refocused}"
        ),
    );

    // 4d) 侧栏文件操作对话框：新建目录 → 重命名 → 删除
    {
        let original_root = root
            .read(cx)
            .sidebar
            .root()
            .map(|path| path.to_path_buf())
            .expect("selftest must have workspace");
        let temp = std::env::temp_dir().join(format!("nn-sidebar-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("seed.txt"), "seed").unwrap();
        root.update(cx, |root, cx| root.set_workspace_root(temp.clone(), cx));

        root.update(cx, |root, cx| {
            crate::sidebar::begin_sidebar_prompt(
                root,
                crate::sidebar::SidebarPromptMode::CreateDir,
                temp.clone(),
                None,
                window,
                cx,
            )
        });
        for ch in "selftestdir".chars() {
            key(window, &ch.to_string(), cx);
        }
        key(window, "enter", cx);
        let dir_created = temp.join("selftestdir").is_dir();

        root.update(cx, |root, cx| {
            crate::sidebar::begin_sidebar_prompt(
                root,
                crate::sidebar::SidebarPromptMode::Rename,
                temp.join("seed.txt"),
                Some("seed.txt".into()),
                window,
                cx,
            )
        });
        key(window, "secondary-a", cx);
        for ch in "renamed.txt".chars() {
            key(window, &ch.to_string(), cx);
        }
        key(window, "enter", cx);
        let renamed = temp.join("renamed.txt").is_file() && !temp.join("seed.txt").exists();

        root.update(cx, |root, cx| {
            crate::sidebar::begin_sidebar_prompt(
                root,
                crate::sidebar::SidebarPromptMode::Delete,
                temp.join("renamed.txt"),
                None,
                window,
                cx,
            )
        });
        key(window, "enter", cx);
        let deleted = !temp.join("renamed.txt").exists();

        probe(
            "侧栏新建目录 / 重命名 / 删除",
            dir_created && renamed && deleted,
            format!("dir={dir_created} renamed={renamed} deleted={deleted}"),
        );
        let _ = std::fs::remove_dir_all(&temp);
        root.update(cx, |root, cx| root.set_workspace_root(original_root, cx));
    }

    // 4e) 编辑区域右键菜单：打开后 Esc 关闭并回到编辑器
    root.update(cx, |root, cx| {
        crate::editor_menu::open(root, point(px(300.), px(200.)), window, cx)
    });
    let editor_menu_opened = root.read(cx).editor_menu_is_open();
    key(window, "escape", cx);
    let editor_menu_closed = !root.read(cx).editor_menu_is_open();
    let editor_refocused = first.read(cx).focus_handle(cx).is_focused(window);
    probe(
        "编辑区域右键菜单打开 / Esc 关闭",
        editor_menu_opened && editor_menu_closed && editor_refocused,
        format!(
            "opened={editor_menu_opened} closed={editor_menu_closed} editor_refocused={editor_refocused}"
        ),
    );

    // 5) Alt+F 打开 / 关闭文件菜单
    key(window, "alt-f", cx);
    let menu_opened = root.read(cx).menu_is_open();
    key(window, "alt-f", cx);
    let menu_closed = !root.read(cx).menu_is_open();
    probe(
        "Alt+F 打开 / 关闭文件菜单",
        menu_opened && menu_closed,
        format!("opened={menu_opened} closed_again={menu_closed}"),
    );

    // 6) Ctrl+Tab 切回新标签，清空内容后 Ctrl+W 关闭（空文本不弹另存为）
    key(window, "secondary-tab", cx);
    for _ in 0..3 {
        key(window, "backspace", cx);
    }
    let emptied = text(&second, cx).is_empty();
    key(window, "secondary-w", cx);
    let (count, active) = root.read(cx).tab_state();
    let focused_first = first.read(cx).focus_handle(cx).is_focused(window);
    probe(
        "Ctrl+W 关闭标签并回到相邻标签",
        emptied && count == 1 && active == 0 && focused_first,
        format!(
            "tabs_after={count} active_after={active} emptied={emptied} focused={focused_first}"
        ),
    );

    // 7) 最近文件菜单：打开最近条目 → 清空记录（执行层，渲染由菜单栏统一负责）
    {
        let recent_path =
            std::env::temp_dir().join(format!("nn-recent-selftest-{}.txt", std::process::id()));
        let _ = std::fs::write(&recent_path, "recent\n");
        let _ = nextnote::storage::push_recent(&recent_path);
        root.update(cx, |root, cx| {
            crate::menu_bar::execute(
                root,
                crate::menu_bar::MenuCommand::OpenRecent(0),
                window,
                cx,
            )
        });
        let opened_path = {
            let active = root.read(cx).active_editor();
            active.and_then(|editor| editor.read(cx).meta().path.clone())
        };
        let opened = opened_path.as_deref() == Some(recent_path.as_path());
        root.update(cx, |root, cx| {
            crate::menu_bar::execute(root, crate::menu_bar::MenuCommand::ClearRecents, window, cx)
        });
        let cleared = nextnote::storage::load_recents().is_empty();
        key(window, "secondary-w", cx);
        let (count, active) = root.read(cx).tab_state();
        probe(
            "最近文件菜单 / 清空记录",
            opened && cleared && count == 1 && active == 0,
            format!("opened={opened} cleared={cleared} tabs={count} active={active}"),
        );
        let _ = std::fs::remove_file(&recent_path);
    }

    // 8) 视觉辅助：开启空白字符 / 行尾空白 / 长行标尺 / 软换行悬挂缩进，
    //    写入带缩进的长行——验证真实窗口里「自绘续行」等新渲染路径不 panic。
    {
        let applied = root.update(cx, |root, cx| {
            root.settings.word_wrap = true;
            root.settings.show_whitespace = true;
            root.settings.show_trailing_whitespace = true;
            root.settings.show_ruler = true;
            root.settings.wrap_hanging_indent = true;
            root.apply_settings(cx);
            root.settings.word_wrap
                && root.settings.show_whitespace
                && root.settings.show_trailing_whitespace
                && root.settings.show_ruler
                && root.settings.wrap_hanging_indent
        });
        if let Some(editor) = root.read(cx).active_editor() {
            editor.update(cx, |e, cx| {
                let long = "这是一行足够长的中文文本用来在普通窗口宽度下自动折行验证悬挂缩进续行自绘是否正确".repeat(8);
                let text = format!("    fn main() {{\n        let msg = \"{long}\";   \n    }}\n");
                e.replace_all_text(&text, cx);
            });
        }
        probe(
            "视觉辅助：空白字符 / 行尾空白 / 长行标尺 / 悬挂缩进",
            applied,
            format!(
                "wrap={} ws={} trailing={} ruler={} hanging={}",
                root.read(cx).settings.word_wrap,
                root.read(cx).settings.show_whitespace,
                root.read(cx).settings.show_trailing_whitespace,
                root.read(cx).settings.show_ruler,
                root.read(cx).settings.wrap_hanging_indent,
            ),
        );
    }

    // 9) 打开识别缩进 + 保存修剪行尾空白（走真实 app 打开 / 保存链路）
    {
        let dir = std::env::temp_dir().join(format!("nn-indent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        // 打开一个 Tab 缩进的文件：检测到 (4, insert_spaces=false)
        let indent_path = dir.join("indent.txt");
        std::fs::write(&indent_path, "\tfoo\n\t\tbar\n").unwrap();
        root.update(cx, |root, cx| {
            root.open_path(indent_path.clone(), cx);
        });
        let detected = root.read(cx).active_editor().map(|editor| {
            let e = editor.read(cx);
            (e.prefs().tab_width, e.prefs().insert_spaces)
        });
        let indent_ok = detected == Some((4, false));

        // 开启保存修剪后，脏文档保存到磁盘应是修剪过的内容
        let trim_path = dir.join("trim.txt");
        std::fs::write(&trim_path, "x\n").unwrap();
        root.update(cx, |root, cx| {
            root.settings.trim_trailing_whitespace_on_save = true;
            root.apply_settings(cx);
            root.open_path(trim_path.clone(), cx);
        });
        if let Some(editor) = root.read(cx).active_editor() {
            editor.update(cx, |e, cx| e.replace_all_text("a   \nb\t \n", cx));
        }
        root.update(cx, |root, cx| root.save_active(cx));
        let disk = std::fs::read_to_string(&trim_path).ok();
        let trim_ok = disk.as_deref() == Some("a\nb\n");

        // 关闭两个临时标签（active 依次是 trim / indent 标签）并恢复设置
        root.update(cx, |root, cx| {
            for _ in 0..2 {
                if let Some(id) = root.tabs.active_item().map(|tab| tab.id) {
                    root.close_tab_by_id(id, cx);
                }
            }
        });
        root.update(cx, |root, cx| {
            root.settings.trim_trailing_whitespace_on_save = false;
            root.apply_settings(cx);
        });
        let (count, active) = root.read(cx).tab_state();
        probe(
            "打开识别缩进 / 保存修剪行尾空白",
            indent_ok && trim_ok && count == 1 && active == 0,
            format!("detected={detected:?} disk={disk:?} tabs={count}"),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 10) 跨文件搜索替换：未打开文件 → 原子写盘（命中 2 处 foo → X）
    {
        let dir = std::env::temp_dir().join(format!("nn-gsreplace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("a.txt");
        std::fs::write(&file, "foo bar\nfoo\n").unwrap();
        let original_root = root
            .read(cx)
            .sidebar
            .root()
            .map(|path| path.to_path_buf())
            .expect("selftest must have workspace");
        root.update(cx, |root, cx| root.set_workspace_root(dir.clone(), cx));
        root.update(cx, |root, cx| crate::global_search::open(root, window, cx));
        root.update(cx, |root, cx| {
            crate::global_search::presearch_sync(root, window, cx, "foo", "X")
        });
        let hits_before = root.read(cx).global_search_hit_count();
        root.update(cx, |root, cx| {
            crate::global_search::replace_all_now(root, window, cx)
        });
        let disk = std::fs::read_to_string(&file).ok();
        let replaced_ok = disk.as_deref() == Some("X bar\nX\n");
        root.update(cx, |root, cx| crate::global_search::close(root, window, cx));
        root.update(cx, |root, cx| root.set_workspace_root(original_root, cx));
        probe(
            "跨文件搜索替换（未打开文件写盘）",
            hits_before >= 1 && replaced_ok,
            format!("hits={hits_before} disk={disk:?}"),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 11) 打开图片 / 二进制文件应被拒绝（不建标签，避免当成巨行整形卡死）
    {
        let dir = std::env::temp_dir().join(format!("nn-binary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let img = dir.join("photo.jpg");
        std::fs::write(
            &img,
            [
                0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00,
            ],
        )
        .unwrap();
        let before = root.read(cx).tab_state().0;
        let opened = root.update(cx, |root, cx| root.open_path(img.clone(), cx));
        let after = root.read(cx).tab_state().0;
        probe(
            "打开图片 / 二进制文件应被拒绝",
            !opened && after == before,
            format!("opened={opened} tabs {before}->{after}"),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    probes
}

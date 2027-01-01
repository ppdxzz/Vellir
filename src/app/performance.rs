//! cargo test --release --locked app::performance -- --ignored --nocapture --test-threads=1
//! Offscreen timings include one CPUI frame. Keep wall-clock thresholds out of unit tests.

use super::*;
use cpui::{Context, Offscreen, Theme};
use std::time::Instant;

fn sample(count: usize) -> String {
    (0..count)
        .map(|i| format!("第{i:05}行 记录 Markdown 编辑器的性能，含数字和英文。\n"))
        .collect()
}

fn report(label: &str, mut ms: Vec<f64>) {
    ms.sort_by(f64::total_cmp);
    let n = ms.len();
    println!(
        "{label} ms (n={n}) median {:.3} p95 {:.3} max {:.3}",
        ms[n / 2],
        ms[(n * 95).div_ceil(100) - 1],
        ms[n - 1]
    );
}

fn measure(label: &str, count: usize, mut frame: impl FnMut()) {
    let mut samples = Vec::new();
    for i in 0..count + 3 {
        let start = Instant::now();
        frame();
        if i >= 3 {
            samples.push(start.elapsed().as_secs_f64() * 1000.);
        }
    }
    report(label, samples);
}

#[test]
#[ignore = "Release offscreen performance sample"]
fn typing_and_mode_switch() {
    let mut app = VellirApp::with_config_and_path(Default::default(), Default::default(), None);
    app.silent_update_checked = true;
    app.config.locale = crate::i18n::Locale::ZhCn;
    app.new_document_now();
    let mut ctx = Context::new(Theme::light());
    let mut screen = Offscreen::new(1200., 780., 2.).unwrap();
    for (label, text) in [
        ("71000 bytes", sample(1000).replace('\n', " ")),
        ("213000 bytes", sample(3000).replace('\n', " ")),
        ("30000 lines", sample(30000)),
    ] {
        app.editor.load_text(&text);
        app.editor.buffer.set_caret(0, false);
        app.editor.request_focus();
        for _ in 0..4 {
            ctx.frame(&mut screen, &mut app);
        }
        measure(&format!("type {label}"), 20, || {
            let version = app.editor.buffer.version();
            ctx.input.text.push('文');
            ctx.frame(&mut screen, &mut app);
            assert_ne!(version, app.editor.buffer.version());
        });
    }
    let start = Instant::now();
    app.editor.toggle_mode();
    ctx.frame(&mut screen, &mut app);
    println!("first mode switch {:.3} ms", start.elapsed().as_secs_f64() * 1000.);
    measure("warm mode switch", 20, || {
        app.editor.toggle_mode();
        ctx.frame(&mut screen, &mut app);
    });
    measure("edit and switch (two frames)", 20, || {
        ctx.input.text.push('文');
        ctx.frame(&mut screen, &mut app);
        app.editor.toggle_mode();
        ctx.frame(&mut screen, &mut app);
    });
    app.editor.buffer.set_caret(0, false);
    measure("scroll", 20, || {
        ctx.input.pointer = Some((800., 400.));
        ctx.input.scroll = 50.;
        ctx.frame(&mut screen, &mut app);
    });
    assert!(app.editor.scroll_y > 0.);
    app.editor.set_mode(crate::editor::EditorMode::LivePreview);
    app.editor.load_text(&sample(3000).replace('\n', " "));
    app.editor.request_focus();
    for _ in 0..4 {
        ctx.frame(&mut screen, &mut app);
    }
    measure("sustained typing 213000 bytes", 200, || {
        let version = app.editor.buffer.version();
        ctx.input.text.push('文');
        ctx.frame(&mut screen, &mut app);
        assert_ne!(version, app.editor.buffer.version());
    });
}

#[test]
#[ignore = "Release offscreen performance sample"]
fn restore_and_first_frame() {
    let dir = tempfile::tempdir().unwrap();
    let text = sample(30000);
    let paths: Vec<_> = (0..16)
        .map(|i| {
            let path = dir.path().join(format!("{i}.md"));
            std::fs::write(&path, &text).unwrap();
            path
        })
        .collect();
    for count in [1, 16] {
        let config = AppConfig {
            startup_behavior: StartupBehavior::RestoreSession,
            last_open_files: paths[..count].to_vec(),
            ..Default::default()
        };
        let mut samples = [vec![], vec![], vec![], vec![]];
        for i in 0..12 {
            let start = Instant::now();
            let mut app = VellirApp::with_config_and_path(config.clone(), Default::default(), None);
            app.silent_update_checked = true;
            assert_eq!(app.tabs.len(), count);
            let built = Instant::now();
            std::hint::black_box(app.tabs.views(
                app.view,
                app.config.locale,
                app.workspace.root.as_deref(),
                app.workspace.revision,
                &app.editor.buffer,
            ));
            let views = Instant::now();
            let mut screen = Offscreen::new(1200., 780., 2.).unwrap();
            let mut ctx = Context::new(Theme::light());
            let before = Instant::now();
            ctx.frame(&mut screen, &mut app);
            let paint = before.elapsed();
            app.config.save_on_tab_switch = true;
            app.editor.buffer.insert_text("文");
            let before = Instant::now();
            app.new_document_now();
            let switch = before.elapsed();
            if i >= 2 {
                for (values, dur) in samples.iter_mut().zip([built - start, views - built, paint, switch]) {
                    values.push(dur.as_secs_f64() * 1000.);
                }
            }
        }
        for (label, times) in ["build", "views", "first frame", "switch and enqueue save"]
            .into_iter()
            .zip(samples)
        {
            report(&format!("{count} file(s) {label}"), times);
        }
    }
}

/// Keep the same byte count while changing the script mix and the number of distinct glyphs.
#[test]
#[ignore = "Release offscreen performance sample"]
fn mixed_paragraph_cold_layout() {
    let mut app = VellirApp::with_config_and_path(Default::default(), Default::default(), None);
    app.silent_update_checked = true;
    app.new_document_now();
    let mut ctx = Context::new(Theme::light());
    let mut screen = Offscreen::new(1200., 780., 2.).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut screen, &mut app);
    }
    for (len, varied) in [(34, false), (50, false), (50, true)] {
        let han = (70 - len) / 2;
        let words: String = "正常的中文编辑器性能测试文稿适合记录日常的各种想法".chars().take(han).collect();
        let latin = &" Markdown editor note with words for a longer page"[..len - han - 5];
        let mut doc = String::with_capacity(2_130_000);
        for i in 0..30_000 {
            if varied {
                for j in 0..han {
                    doc.push(char::from_u32(0x4e00 + ((i * han + j) % 3000) as u32).unwrap());
                }
            } else {
                doc.push_str(&words);
            }
            doc.push_str(&format!("{i:05}{latin}\n"));
        }
        assert_eq!(doc.len(), 2_130_000);
        let mut samples = [vec![], vec![]];
        for i in 0..7 {
            app.editor.set_mode(crate::editor::EditorMode::LivePreview);
            app.editor.load_text(&doc);
            for (mode, times) in samples.iter_mut().enumerate() {
                let start = Instant::now();
                if mode == 1 {
                    app.editor.toggle_mode();
                }
                ctx.frame(&mut screen, &mut app);
                if i >= 2 {
                    times.push(start.elapsed().as_secs_f64() * 1000.);
                }
            }
        }
        for (action, times) in ["first", "source"].into_iter().zip(samples) {
            report(&format!("{len} chars varied={varied} {action}"), times);
        }
    }
}

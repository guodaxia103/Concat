// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Exercise desktop quick cut through row gestures and the toolbar.
//! The legacy batch split overlay is mounted directly for component coverage only.
#![recursion_limit = "1024"]

use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod fixture {
    slint::slint! {
        #[edition = "1.19"]
        import { TranscriptPage, Transcript, TranscriptLineData, TranscriptWordData, TranscriptStage }
            from "../ui/workspace/transcript-page.slint";
        import { TranscriptTools } from "../ui/workspace/transcript-tools.slint";
        import { DropRecognition } from "../ui/workspace/drop-recognition.slint";
        import { I18n } from "../ui/i18n.slint";
        import { Theme } from "../ui/theme/theme.slint";
        export { Transcript, TranscriptLineData, TranscriptWordData, TranscriptStage, I18n, Theme }
        export component Desktop inherits Window {
            in property <length> pane-width: 332px;
            in property <bool> show-page: true;
            if root.show-page: TranscriptPage { x: 0; y: 0; width: root.pane-width; height: parent.height; task-rail: true; }
            if Transcript.popup >= 0: TranscriptTools {
                x: 0; y: 0; width: parent.width; height: parent.height;
            }
            if Transcript.recognizing-drop: DropRecognition {
                width: parent.width; height: parent.height; title-height: 32px;
            }
        }
    }
}
use fixture::*;

struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);

impl Platform for Headless {
    fn duration_since_start(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.1.get())
    }

    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn quick_cut_opens_the_correct_surface_and_cancels_only_pending_splits() {
    let window = MinimalSoftwareWindow::new(Default::default());
    let clock = Rc::new(Cell::new(1000));
    slint::platform::set_platform(Box::new(Headless(window.clone(), clock.clone()))).unwrap();
    let ui = Desktop::new().unwrap();
    let labels: serde_json::Value =
        serde_json::from_str(include_str!("../locales/zh-Hans.json")).unwrap();
    let english: serde_json::Value =
        serde_json::from_str(include_str!("../locales/en.json")).unwrap();
    let plain = labels.clone();
    let i18n = ui.global::<I18n>();
    i18n.set_lang("zh-Hans".into());
    let badge = Rc::new(RefCell::new(String::new()));
    let shown = badge.clone();
    i18n.on_lookup(move |lang, key| {
        let words = if lang == "en" { &english } else { &plain };
        let text = words[key.as_str()].as_str().unwrap_or("");
        if key == "transcript.listenFirst" {
            text.clone_into(&mut shown.borrow_mut());
        }
        text.into()
    });
    ui.global::<I18n>().on_lookup1(move |_, key, arg| {
        labels[key.as_str()]
            .as_str()
            .unwrap_or("")
            .replace("{0}", &arg)
            .into()
    });
    let page = ui.global::<Transcript>();
    let rgb = |c: slint::Color| [c.red(), c.green(), c.blue()];
    let accent = rgb(ui.global::<Theme>().get_accent());
    let theme = ui.global::<Theme>();
    let field = rgb(if theme.get_dark() {
        theme.get_well()
    } else {
        theme.get_field()
    });
    page.set_stage(TranscriptStage::Heard);
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![
        TranscriptLineData {
            text: "字幕测试".into(),
            time: "00:11.82".into(),
            ..Default::default()
        },
    ])));
    page.set_playing_line(0);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    let caret = Rc::new(Cell::new(0));
    let position = caret.clone();
    page.on_toolbar_action(move |action, line, offset, text| {
        if action == 23 {
            assert_eq!(line, 0);
            assert_eq!(text, "字幕测试");
            position.set(offset);
        }
        if action == 5 {
            assert_eq!(line, 0);
        }
        log.borrow_mut().push(action);
    });
    let searches = Rc::new(RefCell::new(Vec::new()));
    let queries = searches.clone();
    page.on_find_edited(move |q| queries.borrow_mut().push(q.to_string()));
    ui.show().unwrap();
    window.set_size(PhysicalSize::new(1024, 768));
    let draw = || {
        let mut pixels = vec![Rgb8Pixel::default(); 1024 * 768];
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 1024);
        });
        pixels
    };
    let click = |x, y| {
        let position = LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
            WindowEvent::PointerExited,
        ] {
            ui.window().dispatch_event(event);
        }
        draw();
    };
    let press = |text: slint::SharedString| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        draw();
    };
    let original = page.get_lines();
    let line = slint::Model::row_data(&original, 0).unwrap();
    // A language switch must translate an existing badge without a row edit.
    let mut suggested = line.clone();
    suggested.suggestion = "transcript.listenFirst".into();
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![suggested])));
    draw();
    let chinese = badge.borrow().clone();
    assert!(!chinese.is_empty());
    i18n.set_lang("en".into());
    draw();
    assert_ne!(*badge.borrow(), chinese);
    i18n.set_lang("zh-Hans".into());
    // Measure the rendered thumb on the real virtual list. A zero-height
    // delegate root used to move a whole page even for a 5px wheel delta.
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![line; 46])));
    page.set_invalid_count(9);
    draw();
    page.set_joinable(slint::ModelRc::new(slint::VecModel::from(vec![
        true, false,
    ])));
    draw();
    click(125., 125.);
    press(slint::platform::Key::Return.into());
    assert_eq!(actions.borrow().as_slice(), &[23]);
    assert_eq!(page.get_popup(), -1, "Enter splits in place");
    assert!(matches!(caret.get(), 3 | 6 | 9), "caret {}", caret.get());
    let hover = |y| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(162., y),
        });
        let pixels = draw();
        pixels
            .chunks_exact(1024)
            .skip(y as usize - 8)
            .take(16)
            .flat_map(|row| &row[..320])
            .filter(|p| [p.r, p.g, p.b] == accent)
            .count()
    };
    assert!(
        hover(151.) > 100,
        "show merge line between adjacent captions"
    );
    assert_eq!(hover(201.), 0, "no merge across a pause");
    hover(151.);
    click(162., 161.);
    assert_eq!(actions.borrow().as_slice(), &[23, 5]);
    assert_eq!(page.get_popup(), -1, "the seam joins in place");
    // The hover trash action targets one row, not the batch at the bottom.
    hover(125.);
    click(302., 125.);
    assert_eq!(actions.borrow().as_slice(), &[23, 5, 24]);
    actions.borrow_mut().clear();
    let thumb = || {
        let pixels = draw();
        (85..727)
            .find(|y| {
                // A theme divider may share the thumb's colour. The thumb
                // always spans several consecutive pixels along the rail.
                (0..4).all(|dy| {
                    let p = pixels[1024 * (y + dy) + 329];
                    (43..=64).contains(&p.r) && (46..=67).contains(&p.g) && (51..=71).contains(&p.b)
                })
            })
            .expect("missing transcript scrollbar")
    };
    let wheel = |x, delta_y| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(x, 330.),
                delta_x: 0.,
                delta_y,
            });
    };
    let advance = |ms| {
        clock.set(clock.get() + ms);
        thumb() as i32
    };
    let top: i32 = thumb() as i32;
    // One notch travels one 50px row. Check the intermediate position as
    // well as the destination, then reverse before a second notch finishes.
    wheel(155., -60.);
    let halfway = advance(32);
    let end = advance(120);
    assert!(
        top < halfway && halfway < end,
        "{top} -> {halfway} -> {end}"
    );
    wheel(155., -60.);
    let interrupted = advance(32);
    wheel(155., 60.);
    let reversed = advance(150);
    assert!((12..=15).contains(&(interrupted - reversed)));
    wheel(155., 120.);
    assert_eq!(advance(150), top);
    for step in 1..=12 {
        wheel(155., -60.);
        let actual = advance(150) - top;
        assert!(
            (actual - (13.7 * step as f32).round() as i32).abs() <= 2,
            "step {step}: {actual}"
        );
    }
    for _ in 0..12 {
        wheel(155., 60.);
    }
    assert_eq!(advance(150), top);
    wheel(155., -5.);
    assert!((1..=2).contains(&(advance(16) - top)));
    wheel(155., 5.);
    assert_eq!(advance(16), top);
    wheel(330., -60.);
    let parked = advance(150);
    assert!((12..=15).contains(&(parked - top)));
    page.set_playing_line(40);
    draw();
    clock.set(clock.get() + 400);
    assert_eq!(thumb() as i32, parked, "playback interrupted reading");
    clock.set(clock.get() + 1500);
    draw();
    page.set_playing_line(42);
    draw();
    clock.set(clock.get() + 200);
    let moving = thumb() as i32;
    clock.set(clock.get() + 900);
    let arrived = thumb() as i32;
    assert!(
        parked < moving && moving < arrived,
        "playback should scroll smoothly"
    );
    page.set_lines(original);
    page.set_playing_line(0);
    page.set_invalid_count(0);
    draw();
    // The automatic job covers both the transcript and the preview. It
    // stays centred on the window as the stage and the pane width change.
    let cancelled = Rc::new(std::cell::Cell::new(0));
    let calls = cancelled.clone();
    page.on_cancel(move || calls.set(calls.get() + 1));
    page.set_recognizing_drop(true);
    for (width, stage) in [
        (240., TranscriptStage::Looking),
        (408., TranscriptStage::Listening),
    ] {
        page.set_stage(stage);
        ui.set_pane_width(width);
        let pixels = draw();
        let pixel = |x: usize, y: usize| {
            let p = pixels[y * 1024 + x];
            [p.r, p.g, p.b]
        };
        // 250 x 252 card centred at (512, 384), with an 88 x 32 button.
        assert_eq!(pixel(480, 470), [0x22, 0x25, 0x29]);
        assert_eq!(pixel(544, 470), [0x22, 0x25, 0x29]);
        assert_ne!(pixel(450, 470), pixel(480, 470));
        assert_ne!(pixel(375, 380), pixel(400, 380));
    }
    page.set_stage(TranscriptStage::Heard);
    draw();
    click(38., 74.);
    assert_eq!(page.get_popup(), -1);
    assert_eq!(cancelled.get(), 0);
    press(slint::platform::Key::Escape.into());
    assert_eq!(cancelled.get(), 1);
    click(512., 470.);
    assert_eq!(cancelled.get(), 2);
    page.set_recognizing_drop(false);
    // Cancelled speech and an undone caption track both need a way back.
    let retries = Rc::new(std::cell::Cell::new(0));
    let retry_log = retries.clone();
    page.on_listen(move || retry_log.set(retry_log.get() + 1));
    page.set_stopped_drop(true);
    for stage in [TranscriptStage::Ready, TranscriptStage::Heard] {
        page.set_stage(stage);
        draw();
        click(80., 23.);
        assert_eq!(page.get_popup(), -1);
        click(190., 212.);
        click(190., 282.);
        assert_eq!(page.get_popup(), 0);
        press(slint::platform::Key::Escape.into());
        assert_eq!(page.get_popup(), -1);
    }
    assert_eq!(retries.get(), 2);
    page.set_stopped_drop(false);
    page.set_stage(TranscriptStage::Heard);
    ui.set_pane_width(332.);
    draw();
    // The left panel stays 332px wide when matching a script.
    click(38., 74.);
    assert_eq!(page.get_popup(), 0);
    click(730., 116.);
    assert_eq!(page.get_popup(), -1);
    for (x, mode) in [(104., 1), (284., 3)] {
        click(x, 74.);
        assert_eq!(page.get_popup(), mode);
        click(640., 39.);
        assert_eq!(page.get_popup(), -1);
    }
    click(284., 74.);
    press("字".into());
    assert_eq!(searches.borrow().last().unwrap(), "字");
    let navigation = Rc::new(RefCell::new(Vec::new()));
    let steps = navigation.clone();
    page.on_find_next(move |forward| steps.borrow_mut().push(forward));
    page.set_find(1);
    page.set_finds(2);
    page.set_exact_count(2);
    page.set_match_starts(slint::ModelRc::from([3]));
    page.set_match_length(3);
    page.set_current_hit(0);
    let pixels = draw();
    let highlighted = |color: [u8; 3]| {
        pixels.chunks_exact(1024).take(170).skip(100).any(|row| {
            row[90..300]
                .iter()
                .filter(|p| [p.r, p.g, p.b] == color)
                .count()
                > 3
        })
    };
    assert!(highlighted(accent), "show the active match in the caption");
    page.set_current_hit(-1);
    page.set_match_starts(slint::ModelRc::default());
    page.set_match_length(0);
    press(slint::platform::Key::Return.into());
    assert!(
        navigation.borrow().is_empty(),
        "Enter skipped the live match"
    );
    press(slint::platform::Key::Return.into());
    click(380., 210.);
    assert_eq!(navigation.borrow().as_slice(), &[true, true]);
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: slint::platform::Key::Shift.into(),
    });
    press(slint::platform::Key::Return.into());
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: slint::platform::Key::Shift.into(),
    });
    assert_eq!(navigation.borrow().as_slice(), &[true, true, false]);
    // Tab edits the replacement without restarting the search. White space
    // alone can't enable either edit, matching the Rust replacement rules.
    press(slint::platform::Key::Tab.into());
    press("　".into());
    click(548., 210.);
    click(624., 210.);
    assert!(actions.borrow().is_empty());
    press("文".into());
    assert_eq!(searches.borrow().last().unwrap(), "字");
    click(548., 210.);
    click(624., 210.);
    assert_eq!(actions.borrow().as_slice(), &[3, 7]);
    actions.borrow_mut().clear();
    press(slint::platform::Key::Tab.into());
    press("幕".into());
    assert_eq!(searches.borrow().last().unwrap(), "字幕");
    page.set_find(-1);
    page.set_finds(0);
    page.set_exact_count(0);
    press(slint::platform::Key::Escape.into());
    assert_eq!(page.get_popup(), -1);
    assert!(searches.borrow().last().unwrap().is_empty());
    // The split editor omits pauses, but seeking must still use the
    // original row numbers. The first visible sentence follows a gap.
    let original = page.get_lines();
    let sample = slint::Model::row_data(&original, 0).unwrap();
    let rows: Vec<_> = (0..40)
        .map(|i| {
            if i % 2 == 0 {
                TranscriptLineData::default()
            } else {
                sample.clone()
            }
        })
        .collect();
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(rows)));
    let spoken: Vec<i32> = (1..40).step_by(2).collect();
    page.set_spoken_rows(slint::ModelRc::new(slint::VecModel::from(spoken)));
    let sought = Rc::new(Cell::new(-1));
    let last = sought.clone();
    page.on_seek_row(move |i| last.set(i));
    draw();
    click(248., 28.);
    // The former batch split button must not open a second segmentation
    // step after transcription. Check the real Smart Trim action as well.
    click(78., 21.);
    assert_eq!(page.get_popup(), -1);
    assert!(actions.borrow().is_empty());
    // Publish review history as the host does, then use the actual Undo button.
    page.set_can_undo_review(true);
    draw();
    click(300., 21.);
    assert_eq!(actions.borrow().as_slice(), &[6]);
    assert_eq!(page.get_popup(), -1);
    page.set_can_undo_review(false);
    draw();
    click(286., 21.);
    assert_eq!(page.get_popup(), 7);
    press(slint::platform::Key::Escape.into());
    assert_eq!(page.get_popup(), -1);
    assert_eq!(actions.borrow().as_slice(), &[6], "no batch split action");
    actions.borrow_mut().clear();

    // Component-only fixture. Count only actions emitted by the overlay.
    page.set_popup(4);
    draw();
    click(430., 71.);
    assert_eq!(sought.get(), 1);
    wheel(430., -60.);
    clock.set(clock.get() + 150);
    draw();
    click(430., 71.);
    assert_eq!(sought.get(), 3);
    click(595., 498.);
    page.set_split_pending(true);
    draw();
    // The host kept a rejected preview pending. Confirm must not close it.
    click(626., 535.);
    assert_eq!(page.get_popup(), 4);
    click(574., 535.);
    click(637., 31.);
    assert_eq!(page.get_popup(), -1);
    assert_eq!(actions.borrow().as_slice(), &[14, 18, 16, 17]);
    page.set_split_pending(false);
    click(22., 22.);
    page.set_lines(original);
    // The two primary actions and sensitive word check use the left pane.
    for (x, y) in [(85., 28.), (248., 28.), (208., 74.)] {
        click(x, y);
        assert_eq!(page.get_popup(), -1);
        click(22., 22.);
    }
    assert_eq!(actions.borrow().last(), Some(&2));

    // The checkbox and both actions must be on the same row even on a
    // narrow desktop. A click must never fall through to a transcript row.
    let controls = Rc::new(RefCell::new(Vec::new()));
    let record = controls.clone();
    page.on_select_pauses(move || record.borrow_mut().push("all"));
    let record = controls.clone();
    page.on_select_none(move || record.borrow_mut().push("cancel"));
    let record = controls.clone();
    page.on_cut_selected(move || record.borrow_mut().push("delete"));
    // Only word gestures should create a selection in the word editor.
    // Echo the endpoints from its callbacks, just as the host publishes them.
    let original = page.get_lines();
    let mut sentence = slint::Model::row_data(&original, 0).unwrap();
    sentence.words = slint::ModelRc::from([TranscriptWordData {
        text: "字幕测试".into(),
        ..Default::default()
    }]);
    page.set_lines(slint::ModelRc::from([sentence.clone(), sentence]));
    let weak = ui.as_weak();
    page.on_pressed(move |line, word, extend| {
        let ui = weak.unwrap();
        let page = ui.global::<Transcript>();
        if !extend {
            page.set_from_line(line);
            page.set_from_word(word);
        }
        page.set_to_line(line);
        page.set_to_word(word);
    });
    let weak = ui.as_weak();
    page.on_dragged(move |line, word| {
        let ui = weak.unwrap();
        let page = ui.global::<Transcript>();
        page.set_to_line(line);
        page.set_to_word(word);
    });
    let record = controls.clone();
    page.on_make_short(move || record.borrow_mut().push("short"));
    draw();
    click(308., 25.);
    let button = PointerEventButton::Left;
    let first = LogicalPosition::new(75., 155.);
    let second = LogicalPosition::new(75., 187.);
    for event in [
        WindowEvent::PointerMoved { position: first },
        WindowEvent::PointerPressed {
            position: first,
            button,
        },
        WindowEvent::PointerMoved { position: second },
        WindowEvent::PointerReleased {
            position: second,
            button,
        },
    ] {
        ui.window().dispatch_event(event);
        draw();
    }
    assert_eq!((page.get_from_line(), page.get_to_line()), (0, 1));
    assert!(!page.get_dragging());
    click(279., 22.);
    press(slint::platform::Key::Delete.into());
    assert_eq!(&*controls.borrow(), &["short", "delete"]);
    click(22., 22.);
    page.set_from_line(-1);
    page.set_lines(original);
    page.set_invalid_count(109);
    page.set_checked_count(109);
    page.set_selected_invalid_count(109);
    for width in [200., 240., 276., 325., 326., 332., 408.] {
        ui.set_pane_width(width);
        draw();
        controls.borrow_mut().clear();
        click(if width < 300. { 16. } else { 24. }, 748.);
        click(width - 78., 748.);
        click(width - 26., 748.);
        assert_eq!(
            &*controls.borrow(),
            &["all", "cancel", "delete"],
            "width {width}"
        );
    }

    // A single-line correction is committed by Enter, never by Escape
    // or by seeking to the row using the time column.
    let edits = Rc::new(RefCell::new(Vec::new()));
    let record = edits.clone();
    let seeks = Rc::new(RefCell::new(Vec::new()));
    let jumped = seeks.clone();
    page.on_toolbar_action(move |action, line, _, text| {
        if action == 22 {
            jumped.borrow_mut().push(line);
        }
        if action == 1 {
            record.borrow_mut().push((line, text.to_string()));
        }
    });
    ui.set_pane_width(276.);
    draw();
    // Compare rendered centers. A 16px checkbox placed at the top of a
    // 28px limit control row still accepts clicks, but is visibly off by 6px.
    let limit = Rc::new(Cell::new(0));
    let observed = limit.clone();
    page.on_over_limit(move |_, n| {
        observed.set(n);
        0
    });
    click(209., 28.);
    // Already enabled when the manuscript opens, without a first click.
    draw();
    assert_eq!(limit.get(), 8);
    for width in [240, 276, 297, 332, 408] {
        ui.set_pane_width(width as f32);
        let pixels = draw();
        let center = |x: usize, color: [u8; 3]| {
            let mut ys = (46..80).filter(|y| {
                let p = pixels[y * 1024 + x];
                [p.r, p.g, p.b] == color
            });
            let top = ys.next().expect("missing control");
            top + ys.next_back().expect("clipped control")
        };
        let check = center(18, accent);
        let action = center(92, field);
        assert!(check.abs_diff(action) <= 2, "misaligned at width {width}");
        // Header ends at 44, divider at 86. Sums are twice the pixel centre.
        assert!(
            check.abs_diff(129) <= 2,
            "off-centre between dividers: {check}"
        );
    }
    ui.set_pane_width(276.);
    draw();
    click(104., 63.);
    press("1".into());
    press("2".into());
    press(slint::platform::Key::Return.into());
    assert_eq!(limit.get(), 12);
    click(104., 63.);
    press("5".into());
    press(slint::platform::Key::Escape.into());
    assert_eq!(limit.get(), 12);
    // A cut is interleaved with live sentences. Clicking on deleted
    // material seeks to its cut edge and never opens a text editor.
    let live = slint::Model::row_data(&page.get_lines(), 0).unwrap();
    let removed = |source_index, text: &str| TranscriptLineData {
        text: text.into(),
        time: "00:00.00".into(),
        removed: true,
        source_index,
        ..Default::default()
    };
    let review = vec![removed(0, "无声 0.8s"), live, removed(1, "今天嗯")];
    page.set_review_rows(slint::ModelRc::new(slint::VecModel::from(review)));
    for (width, top) in [(200., 120), (276., 90), (332., 90)] {
        ui.set_pane_width(width);
        draw();
        let (hx, hy) = if width == 200. {
            (18., 95.)
        } else {
            (144., 65.)
        };
        click(hx, hy);
        let pixels = draw();
        let check = pixels[61 * 1024 + 18];
        assert_eq!([check.r, check.g, check.b], accent);
        let red = |start: usize| {
            (start..start + 30)
                .map(|y| {
                    (56..150)
                        .filter(|x| {
                            let p = pixels[1024 * y + x];
                            p.r > 195 && p.g < 155 && p.b < 160
                        })
                        .count()
                })
                .max()
                .unwrap()
        };
        assert!(
            red(top) > 20 && red(top + 80) > 20,
            "missing strike at {width}"
        );
        assert_eq!(red(top + 40), 0);
        click(110., (top + 15) as f32);
        click(85., (top + 95) as f32);
        assert_eq!(*seeks.borrow(), [0, 1], "jump to both cut edges at {width}");
        seeks.borrow_mut().clear();
        assert!(edits.borrow().is_empty());
        click(hx, hy);
    }
    page.set_review_rows(Default::default());
    ui.set_pane_width(276.);
    draw();
    click(18., 63.);
    click(24., 102.);
    click(116., 102.);
    press("字".into());
    press(slint::platform::Key::Escape.into());
    assert!(edits.borrow().is_empty());
    click(116., 102.);
    press("好".into());
    press(slint::platform::Key::Return.into());
    assert_eq!(edits.borrow().len(), 1);
    // No publication simulates a protected caption. Keep the input
    // through a complete unmount and remount of the media tab.
    let pending = page.get_edit_text();
    assert_eq!(page.get_edit_row(), 0);
    ui.set_show_page(false);
    draw();
    ui.set_show_page(true);
    draw();
    assert_eq!(page.get_edit_text(), pending);
    assert_eq!(page.get_edit_row(), 0);
    for bad in ["　 ".to_owned(), "字".repeat(257)] {
        page.set_edit_text(bad.into());
        draw();
        press(slint::platform::Key::Return.into());
        assert_eq!(edits.borrow().len(), 1);
        assert_eq!(page.get_edit_row(), 0);
    }
    page.set_edit_text("字".repeat(256).into());
    draw();
    press(slint::platform::Key::Return.into());
    assert_eq!(edits.borrow().len(), 2);
    let mut corrected = slint::Model::row_data(&page.get_lines(), 0).unwrap();
    corrected.text = page.get_edit_text();
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![corrected])));
    page.set_manuscript(page.get_edit_text());
    draw();
    assert_eq!(page.get_edit_row(), -1);
    page.set_edit_row(0);
    page.set_edit_text("pending".into());
    page.set_turned(page.get_turned() + 1);
    draw();
    assert_eq!(page.get_edit_row(), -1);
    let edits = edits.borrow();
    assert_eq!(edits[0].0, 0);
    assert!(edits[0].1.contains('好') && edits[0].1.chars().count() == 5);
}

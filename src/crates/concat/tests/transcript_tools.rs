// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Exercise the real desktop toolbar, with a narrow pane and a window-sized overlay.
#![recursion_limit = "1024"]

use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    import { TranscriptPage, Transcript, TranscriptLineData, TranscriptStage }
        from "../ui/workspace/transcript-page.slint";
    import { TranscriptTools } from "../ui/workspace/transcript-tools.slint";
    import { DropRecognition } from "../ui/workspace/drop-recognition.slint";
    import { I18n } from "../ui/i18n.slint";
    export { Transcript, TranscriptLineData, TranscriptStage, I18n }
    export component Desktop inherits Window {
        in property <length> pane-width: 332px;
        TranscriptPage { x: 0; y: 0; width: root.pane-width; height: parent.height; task-rail: true; }
        if Transcript.popup >= 0: TranscriptTools {
            x: 0; y: 0; width: parent.width; height: parent.height;
        }
        if Transcript.recognizing-drop: DropRecognition {
            width: parent.width; height: parent.height; title-height: 32px;
        }
    }
}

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
    let plain = labels.clone();
    ui.global::<I18n>()
        .on_lookup(move |_, key| plain[key.as_str()].as_str().unwrap_or("").into());
    ui.global::<I18n>().on_lookup1(move |_, key, arg| {
        labels[key.as_str()]
            .as_str()
            .unwrap_or("")
            .replace("{0}", &arg)
            .into()
    });
    let page = ui.global::<Transcript>();
    page.set_stage(TranscriptStage::Heard);
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![
        TranscriptLineData {
            text: "字幕测试".into(),
            time: "00:01".into(),
            ..Default::default()
        },
    ])));
    page.set_playing_line(0);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let log = actions.clone();
    page.on_toolbar_action(move |action, _, _, _| log.borrow_mut().push(action));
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
    // Measure the rendered thumb on the real virtual list. A zero-height
    // delegate root used to move a whole page even for a 5px wheel delta.
    let original = page.get_lines();
    let line = slint::Model::row_data(&original, 0).unwrap();
    page.set_lines(slint::ModelRc::new(slint::VecModel::from(vec![line; 46])));
    page.set_invalid_count(9);
    draw();
    let thumb = || {
        let pixels = draw();
        (105..727)
            .find(|y| {
                let p = pixels[1024 * y + 329];
                // The thumb gets brighter while the pointer is over the gutter.
                (43..=64).contains(&p.r) && (46..=67).contains(&p.g) && (51..=71).contains(&p.b)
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
        thumb()
    };
    let top: i32 = thumb() as i32;
    assert!((1..=2).contains(&(wheel(155., -5.) as i32 - top)));
    for step in 1..=12 {
        let actual = wheel(155., -60.) as i32 - top;
        assert!(
            (actual - (1 + 16 * step)).abs() <= 3,
            "step {step}: {actual}"
        );
    }
    for _ in 0..12 {
        wheel(155., 60.);
    }
    assert_eq!(wheel(155., 5.) as i32, top);
    let parked = wheel(330., -60.) as i32;
    assert!((14..=17).contains(&(parked - top)));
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
    for (x, mode) in [(104., 1), (228., 3)] {
        click(x, 74.);
        assert_eq!(page.get_popup(), mode);
        click(640., 39.);
        assert_eq!(page.get_popup(), -1);
    }
    click(228., 74.);
    press("字".into());
    press(slint::platform::Key::Return.into());
    assert!(searches.borrow().iter().any(|s| s == "字"));
    press(slint::platform::Key::Escape.into());
    assert_eq!(page.get_popup(), -1);
    assert!(searches.borrow().last().unwrap().is_empty());
    click(295., 74.);
    assert_eq!(page.get_popup(), 4);
    click(595., 498.);
    page.set_split_pending(true);
    draw();
    click(574., 535.);
    click(637., 31.);
    assert_eq!(page.get_popup(), -1);
    assert_eq!(actions.borrow().as_slice(), &[15, 14, 16, 17]);
    // The two primary actions and sensitive word check use the left pane.
    for (x, y) in [(85., 28.), (248., 28.), (166., 74.)] {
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
    page.on_toolbar_action(move |action, line, _, text| {
        if action == 1 {
            record.borrow_mut().push((line, text.to_string()));
        }
    });
    ui.set_pane_width(276.);
    draw();
    click(209., 28.);
    // Compare rendered centers. A 16px checkbox placed at the top of a
    // 28px limit control row still accepts clicks, but is visibly off by 6px.
    click(48., 63.);
    for width in [240, 276, 297, 332, 408] {
        ui.set_pane_width(width as f32);
        let pixels = draw();
        let center = |x: usize, color: [u8; 3]| {
            let mut ys = (44..80).filter(|y| {
                let p = pixels[y * 1024 + x];
                [p.r, p.g, p.b] == color
            });
            let top = ys.next().expect("missing control");
            top + ys.next_back().expect("clipped control")
        };
        let check = center(18, [0x25, 0x49, 0xf6]);
        let action = center(width - 14, [0x25, 0x29, 0x2f]);
        assert!(check.abs_diff(action) <= 2, "misaligned at width {width}");
    }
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
    let edits = edits.borrow();
    assert_eq!(edits[0].0, 0);
    assert!(edits[0].1.contains('好') && edits[0].1.chars().count() == 5);
}

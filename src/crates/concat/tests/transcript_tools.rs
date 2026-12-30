// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Jareer Abdullah and Concat contributors

//! Exercise the real desktop toolbar, with a narrow pane and a window-sized overlay.
#![recursion_limit = "1024"]

use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};
use std::cell::RefCell;
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    import { TranscriptPage, Transcript, TranscriptLineData, TranscriptStage }
        from "../ui/workspace/transcript-page.slint";
    import { TranscriptTools } from "../ui/workspace/transcript-tools.slint";
    import { I18n } from "../ui/i18n.slint";
    export { Transcript, TranscriptLineData, TranscriptStage, I18n }
    export component Desktop inherits Window {
        in property <length> pane-width: 332px;
        TranscriptPage { x: 0; y: 0; width: root.pane-width; height: parent.height; task-rail: true; }
        if Transcript.popup >= 0: TranscriptTools {
            x: 0; y: 0; width: parent.width; height: parent.height;
        }
    }
}

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn quick_cut_opens_the_correct_surface_and_cancels_only_pending_splits() {
    let window = MinimalSoftwareWindow::new(Default::default());
    slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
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
    draw();
    // The left panel stays 332px wide. Only script matching is centred.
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
    // 28px button row still accepts clicks, but is visibly off by 6px.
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

// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use concat_doc::{
    Tick,
    commands::{CaptionEdit, ClipMove, Command},
    model::Content,
};

fn fixture(folder: &Path) {
    let draft = json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "app":{"draftName":"Demo"},"timeline":{"timelineVersion":3,"size":{"width":1080,"height":1920},
        "medias":[{"startTime":0,"endTime":1700,"resource":{"assetPath":folder.join("offline.mp4"),"durationMs":1800}}],
        "bubbles":[{"type":4,"startTime":0,"endTime":1200,"bubbleFormula":{"textPieceFormulas":[{"text":"原字幕"}]}}]}});
    fs::write(folder.join("draft"), draft.to_string()).unwrap();
    fs::write(folder.join("draft.info"), "{}").unwrap();
}

#[test]
fn edit_relink_save_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("input");
    fs::create_dir(&src).unwrap();
    fixture(&src);
    let original = fs::read(src.join("draft")).unwrap();
    let location = dir.path().to_str().unwrap();
    let a = prepare(&src.join("draft.info"))
        .unwrap()
        .publish(location, None)
        .unwrap();
    let b = prepare(&src.join("draft"))
        .unwrap()
        .publish(location, None)
        .unwrap();
    assert_ne!(a.path, b.path);
    let report: Value =
        serde_json::from_slice(&fs::read(Path::new(&a.path).join("kaipai-import.json")).unwrap())
            .unwrap();
    let bytes = fs::read(crate::session::document_path(Path::new(&a.path))).unwrap();
    assert_eq!(
        report["projectSha256"],
        format!("{:x}", Sha256::digest(bytes))
    );
    assert_eq!(report["portraitMasks"], 0);
    let mut session = Session::open_info(&a).unwrap();
    let doc = session.document();
    let item = doc
        .items
        .iter()
        .find(|(_, i)| matches!(i.content, Content::Title(_)))
        .unwrap()
        .0;
    let media = doc.media.iter().next().unwrap().0;
    let path = dir
        .path()
        .join("replacement.mp4")
        .to_string_lossy()
        .into_owned();
    session
        .apply(&Command::UpdateMediaPath {
            media,
            path: path.clone(),
        })
        .unwrap();
    session
        .apply(&Command::EditCaptions {
            edits: vec![CaptionEdit::SetText {
                item,
                text: "改字".into(),
            }],
        })
        .unwrap();
    let start = Tick::new(70560000);
    session
        .apply(&Command::MoveClips {
            moves: vec![ClipMove {
                item,
                start,
                lane: None,
            }],
        })
        .unwrap();
    session.save(None).unwrap();
    drop(session);
    let saved = Session::open_info(&a).unwrap().document();
    assert_eq!(saved.media.get(media).unwrap().path, path);
    let title = saved.items.get(item).unwrap();
    assert_eq!(title.start, start);
    assert!(matches!(&title.content,Content::Title(t) if t.content=="改字"));
    assert_eq!(fs::read(src.join("draft")).unwrap(), original);
}

#[test]
fn changed_draft_and_unsafe_locations_leave_no_project() {
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    fixture(src.path());
    assert!(
        prepare(src.path())
            .unwrap()
            .publish(src.path().to_str().unwrap(), None)
            .is_err()
    );
    let snapshot = prepare(src.path()).unwrap();
    fs::write(src.path().join("draft"), "{}").unwrap();
    assert!(
        snapshot
            .publish(out.path().to_str().unwrap(), None)
            .is_err()
    );
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    for path in [
        "https://example.com/a.mp4",
        "//network/share/file.mp4",
        "relative.mp4",
        "/a.cmd",
    ] {
        assert!(!local(path));
    }
}

#[test]
fn rejected_media_stops_before_later_invalid_objects() {
    let dir = tempfile::tempdir().unwrap();
    let draft = json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "timeline":{"timelineVersion":3,"size":{"width":64,"height":64},
        "medias":[{"startTime":0,"endTime":500,"resource":{"assetPath":"relative.mp4","width":64,"height":64}},
        {"startTime":500,"endTime":400}],
        "scenes":[{"sceneId":604000627,"startTime":100,"endTime":200}] }});
    fs::write(dir.path().join("draft"), draft.to_string()).unwrap();
    let error = prepare(dir.path()).err().unwrap();
    assert!(error.contains("non-local"), "{error}");
}

fn checkerboard(folder: &Path, shake: bool) -> Vec<concat_export::ExportClip> {
    let path = folder.join("grid.png");
    if !path.exists() {
        let file = fs::File::create(&path).unwrap();
        let mut encoder = png::Encoder::new(file, 64, 64);
        encoder.set_color(png::ColorType::Rgb);
        let pixels: Vec<u8> = (0..64 * 64)
            .flat_map(|i| {
                let level = if (i / 128 + i % 64 / 2) % 2 == 0 {
                    0
                } else {
                    255
                };
                [level; 3]
            })
            .collect();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    let mut draft = json!({"format":"actionstudio.kpfTimeline","type":"kpfTimelineDraft","schemaVersion":2,
        "timeline":{"timelineVersion":3,"size":{"width":64,"height":64},
        "medias":[{"startTime":0,"endTime":500,"resource":{"assetPath":path,"resourceType":1}},
        {"startTime":500,"endTime":1000,"resource":{"assetPath":path,"resourceType":1}}]}});
    if shake {
        draft["timeline"]["medias"][0]["transition"] = json!({"subCategoryIDString":"603093539"});
    }
    fs::write(folder.join("draft"), draft.to_string()).unwrap();
    let imported = prepare(folder).unwrap();
    let document = &imported.plan.document;
    assert!(imported.report()["files"][0]["online"] == true);
    let sequence = document.sequences.iter().next().unwrap().0;
    concat_export::flatten::clips(document, sequence, None)
}

fn grid_preview(clips: &[concat_export::ExportClip]) -> concat_export::PreviewPlan {
    concat_export::preview_plan(
        clips,
        64,
        64,
        24,
        1,
        concat_export::ColorSpace::Sdr,
        [0, 0, 0, 255],
    )
}

#[test]
fn shake_checkerboard_has_no_preview_pass_outside_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let pool = concat_media::ReaderPool::new(4 << 20, 2);
    let plain = grid_preview(&checkerboard(dir.path(), false));
    let shake = grid_preview(&checkerboard(dir.path(), true));
    for frame in [2, 8, 9, 11, 12, 15, 17, 22] {
        let sources = |plan| {
            concat_export::preview_sources_of(&pool, plan, f64::from(frame) / 24., false).unwrap()
        };
        let expected = sources(&plain);
        let actual = sources(&shake);
        assert_eq!(actual.plan().layers.len(), 1);
        let outside = !(9..=15).contains(&frame);
        assert_eq!(
            actual.plan().layers[0].effects.is_empty(),
            outside,
            "frame {frame}"
        );
        if outside {
            let pixels = |s: &concat_export::PreviewSources| {
                s.composite(&mut concat_render::CpuCompositor).into_pixels()
            };
            assert_eq!(pixels(&actual), pixels(&expected), "frame {frame}");
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a shader-capable GPU and H.264 encoder"]
fn shake_checkerboard_gpu_preview_and_export() {
    use concat_media::{DecodeOptions, Decoder, FrameSource};
    use std::sync::atomic::AtomicBool;
    let dir = tempfile::tempdir().unwrap();
    let pool = concat_media::ReaderPool::new(4 << 20, 2);
    let draw = |shake: bool| {
        let clips = checkerboard(dir.path(), shake);
        let plan = grid_preview(&clips);
        let output = dir
            .path()
            .join(if shake { "shake.mp4" } else { "plain.mp4" });
        let mut request: concat_export::ExportRequest = serde_json::from_value(json!({
            "width":64,"height":64,"rateNum":24,"rateDen":1,"clips":[],
            "output":output,"crf":0,"preset":"ultrafast"
        }))
        .unwrap();
        request.clips = clips;
        concat_export::render(
            &request,
            concat_export::Reporter {
                progress: &mut |_, _, _| {},
                cancel: &AtomicBool::new(false),
            },
        )
        .unwrap();
        let mut decoder = Decoder::open(output, &DecodeOptions::default()).unwrap();
        let mut frames = Vec::new();
        for n in 0..24 {
            let exported = decoder.next_frame().unwrap().unwrap();
            let preview =
                concat_export::preview_sources_of(&pool, &plan, f64::from(n) / 24., false).unwrap();
            frames.push([preview.pixels(true).unwrap(), exported.into_pixels()]);
        }
        frames
    };
    let plain = draw(false);
    let shake = draw(true);
    for frame in [2, 8, 9, 11, 12, 15, 17, 22] {
        for stream in 0..2 {
            let (a, b) = (&plain[frame][stream], &shake[frame][stream]);
            assert_eq!(a.len(), b.len());
            let diff = a
                .iter()
                .zip(b)
                .map(|(x, y)| usize::from(x.abs_diff(*y)))
                .sum::<usize>();
            if (9..=15).contains(&frame) {
                assert!(
                    diff > a.len(),
                    "frame {frame}, stream {stream}, diff {diff}"
                );
            } else {
                assert!(
                    diff <= a.len(),
                    "frame {frame}, stream {stream}, diff {diff}"
                );
            }
        }
    }
}

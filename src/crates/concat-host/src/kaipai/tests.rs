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

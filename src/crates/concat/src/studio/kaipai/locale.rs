// SPDX-License-Identifier: AGPL-3.0-or-later
//! Fork-specific copy. Keep both languages paired and follow the active
//! editor language without adding vendor keys to every upstream catalogue.
pub(crate) fn asset_text(key: &str) -> String {
    translate(&crate::i18n::current(), key).to_owned()
}

pub(super) fn translate<'a>(lang: &str, key: &'a str) -> &'a str {
    let (en, zh) = match key {
        "kaipai.source" => ("KaiPai", "开拍"),
        "kaipai.imported" => (
            "KaiPai project imported. See kaipai-import.json for compatibility details.",
            "开拍工程已导入，兼容性详情见 kaipai-import.json",
        ),
        "kaipai.rays" => ("Light rays", "放射光线"),
        "kaipai.window" => ("Inset", "背景小窗"),
        "kaipai.shrink" => ("Zoom out", "缩小"),
        "kaipai.push" => ("Push", "推移"),
        "kaipai.sync" => ("Sync", "同步"),
        "kaipai.busy" => ("Syncing…", "同步中…"),
        "kaipai.add" => ("Apply", "应用"),
        "kaipai.only" => ("Preview", "仅预览"),
        "kaipai.empty" => (
            "No local assets for this page. Sync after downloading in KaiPai.",
            "此页暂无本地素材。在开拍下载后点击同步。",
        ),
        "kaipai.favoritesError" => (
            "Cannot update favorites. Check file access or restore the list.",
            "无法更新收藏，请检查文件权限或恢复收藏列表。",
        ),
        "kaipai.failed" => (
            "Sync failed. Previous results retained.",
            "同步失败，已保留上次结果。",
        ),
        "kaipai.text" => ("Text", "文字"),
        "kaipai.font" => ("Fonts", "字体"),
        "kaipai.motion" => ("Motion", "动画"),
        "kaipai.audio" => ("Audio", "音频"),
        "kaipai.caption" => ("Captions", "字幕"),
        "kaipai.effect" => ("Effects", "特效"),
        "kaipai.sticker" => ("Stickers", "贴纸"),
        "kaipai.cut" => ("Transitions", "转场"),
        "kaipai.template" => ("Sample", "样例"),
        "kaipai.dress" => ("Caption styles", "字幕换装"),
        "kaipai.dressHint" => (
            "Restyle unlocked caption lanes, keeping words and positions",
            "更换未锁定字幕轨的样式，保留原文和位置",
        ),
        "kaipai.needCaptions" => (
            "Generate captions or unlock a caption lane first.",
            "请先生成字幕或解锁字幕轨。",
        ),
        "kaipai.cover" => ("Covers", "仅封面"),
        "kaipai.audioHint" => (
            "Click to listen • Apply at playhead",
            "点击试听 · 从播放头添加",
        ),
        "kaipai.textHint" => (
            "Style selected text or add at playhead",
            "选中文字换样式，未选时新增",
        ),
        "kaipai.cutHint" => ("Select a clip next to a cut", "选中切点相邻的视频片段"),
        "kaipai.templateHint" => ("Adds editable sample layers only", "添加可编辑的示例图层"),
        "kaipai.insertHint" => ("Add at playhead", "从播放头添加"),
        "kaipai.missing" => ("Asset is missing. Sync again.", "素材已失效，请重新同步。"),
        "kaipai.videoHint" => ("Select an unlocked video clip", "请选择未锁定的视频片段"),
        "kaipai.saved" => ("Added • Undo to revert", "已应用，可撤销"),
        "kaipai.syncError" => (
            "Could not apply the asset. Check files and track locks.",
            "应用失败，请检查素材文件和轨道锁定。",
        ),
        "kaipai.static" => ("Static", "静态"),
        "kaipai.play" => ("Listen", "试听"),
        "kaipai.approx" => ("Approx.", "近似"),
        "kaipai.emptySync" => (
            "No local KaiPai packages or imports found.",
            "未发现开拍缓存或导入工程。",
        ),
        "kaipai.inferred" => ("Estimated style", "推断样式"),
        "kaipai.packed" => ("Editable version created", "包装完成，已新建可编辑时间线"),
        "kaipai.adapted" => ("Adapted to your captions", "已按当前字幕生成适配版"),
        "kaipai.partial" => ("Some resources unavailable", "部分资源缺失，已生成简化版"),
        "kaipai.cues" => (
            "Create captions, then choose the template again",
            "请先生成字幕，再点选模板",
        ),
        "kaipai.find" => ("Search templates", "搜索模板"),
        "kaipai.all" => ("All", "全部"),
        "kaipai.noSaved" => (
            "Star a Concat or KaiPai template to see it here.",
            "在 Concat 或开拍模板上点星号即可收藏",
        ),
        "kaipai.star" => ("Favorites", "收藏"),
        "kaipai.noResults" => ("No matching templates", "没有匹配的模板"),
        "kaipai.presetsMissing" => (
            "Wait for sync or check the local material package",
            "请等待同步完成，或检查本地素材包",
        ),
        "kaipai.packFail" => (
            "Check source timeline and local template files",
            "请检查原片时间线和本地模板资源",
        ),
        _ => return key,
    };
    if lang.starts_with("zh") { zh } else { en }
}

#[cfg(test)]
mod tests {
    use super::translate;

    #[test]
    fn shelf_labels_follow_the_window_language() {
        for code in ["zh-Hans", "zh-CN", "zh-TW"] {
            assert_eq!(translate(code, "kaipai.source"), "开拍");
        }
        assert_eq!(translate("de", "kaipai.source"), "KaiPai");
        assert_eq!(translate("zh", "unknown"), "unknown");
    }
}

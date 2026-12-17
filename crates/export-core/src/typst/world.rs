use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use takeaway_asset_download::Asset;

use chrono::{Datelike, Timelike};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

type Fonts = (Vec<Font>, LazyHash<FontBook>);

static LIBRARY: OnceLock<LazyHash<Library>> = OnceLock::new();
static BUILT_IN: OnceLock<Fonts> = OnceLock::new();
static WITH_PRETENDARD: OnceLock<Fonts> = OnceLock::new();

/// Pretendard, the body font (Latin and Korean), arrives on the first PDF instead of shipping.
pub static PRETENDARD: [Asset; 4] = [
    Asset {
        file: concat!(
            "3ffbacde6ab8411f",
            "1d2db54bb9b1f0b3",
            "ee2a738932033722",
            "cf0388c06aed1c93",
            ".otf"
        ),
        sha256: concat!(
            "3ffbacde6ab8411f",
            "1d2db54bb9b1f0b3",
            "ee2a738932033722",
            "cf0388c06aed1c93"
        ),
        size: 1574352,
        bundled: Some(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fonts/Pretendard-Regular.otf"
        )),
    },
    Asset {
        file: concat!(
            "d39e50e4bb52b499",
            "3b6a4eeb821a1712",
            "54745bd824446af0",
            "1e1f616b89fface0",
            ".otf"
        ),
        sha256: concat!(
            "d39e50e4bb52b499",
            "3b6a4eeb821a1712",
            "54745bd824446af0",
            "1e1f616b89fface0"
        ),
        size: 1584068,
        bundled: Some(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fonts/Pretendard-Medium.otf"
        )),
    },
    Asset {
        file: concat!(
            "c89bc43027dc7cde",
            "5726e96223376f8e",
            "ec09302b2fc1f814",
            "7fd5b57cfc376118",
            ".otf"
        ),
        sha256: concat!(
            "c89bc43027dc7cde",
            "5726e96223376f8e",
            "ec09302b2fc1f814",
            "7fd5b57cfc376118"
        ),
        size: 1583704,
        bundled: Some(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fonts/Pretendard-SemiBold.otf"
        )),
    },
    Asset {
        file: concat!(
            "2e91915fab54df71",
            "cc9598ebf608b2bd",
            "b54c6fe3c066ac61",
            "dff0bc44fca71cc7",
            ".otf"
        ),
        sha256: concat!(
            "2e91915fab54df71",
            "cc9598ebf608b2bd",
            "b54c6fe3c066ac61",
            "dff0bc44fca71cc7"
        ),
        size: 1576660,
        bundled: Some(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fonts/Pretendard-Bold.otf"
        )),
    },
];
const PRETENDARD_WAIT: Duration = Duration::from_secs(30);

fn library() -> &'static LazyHash<Library> {
    LIBRARY.get_or_init(|| LazyHash::new(Library::default()))
}

fn built_in() -> Vec<Font> {
    // Only what the template sets: Libertinus Serif for the title and as the body until Pretendard
    // arrives, DejaVu Sans Mono for code, Noto Sans Devanagari for Hindi (Pretendard has none).
    // Typst's full set adds 6.8 MB of math and Computer Modern faces an export never reaches,
    // since Markdown `$` is escaped.
    const FILES: [&[u8]; 8] = [
        include_bytes!("../../fonts/LibertinusSerif-Regular.otf"),
        include_bytes!("../../fonts/LibertinusSerif-Italic.otf"),
        include_bytes!("../../fonts/LibertinusSerif-Bold.otf"),
        include_bytes!("../../fonts/LibertinusSerif-BoldItalic.otf"),
        include_bytes!("../../fonts/DejaVuSansMono.ttf"),
        include_bytes!("../../fonts/DejaVuSansMono-Bold.ttf"),
        include_bytes!("../../fonts/NotoSansDevanagari-Regular.ttf"),
        include_bytes!("../../fonts/NotoSansDevanagari-Bold.ttf"),
    ];
    FILES
        .into_iter()
        .flat_map(|data| Font::iter(Bytes::new(data)))
        .collect()
}

fn book(fonts: Vec<Font>) -> Fonts {
    let font_book = FontBook::from_fonts(fonts.iter());
    (fonts, LazyHash::new(font_book))
}

fn with_pretendard() -> Result<&'static Fonts, takeaway_asset_download::Error> {
    if let Some(fonts) = WITH_PRETENDARD.get() {
        return Ok(fonts);
    }
    let mut fonts = built_in();
    for asset in &PRETENDARD {
        let bytes = std::fs::read(takeaway_asset_download::wait(asset, PRETENDARD_WAIT)?)?;
        fonts.extend(Font::iter(Bytes::new(bytes)));
    }
    Ok(WITH_PRETENDARD.get_or_init(|| book(fonts)))
}

fn has_hangul(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7AF}')
    })
}

/// macOS's own CJK faces, read only when a PDF has that script: nothing ships or downloads.
struct SystemFaces {
    language: &'static str,
    family: &'static str,
    paths: &'static [&'static str],
}

/// W3 for body text, W6 for bold.
const JAPANESE: SystemFaces = SystemFaces {
    language: "Japanese",
    family: "Hiragino Sans",
    paths: &[
        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
        "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
    ],
};
/// One file holds W3 and W6.
const SIMPLIFIED_CHINESE: SystemFaces = SystemFaces {
    language: "Chinese",
    family: "Hiragino Sans GB",
    paths: &["/System/Library/Fonts/Hiragino Sans GB.ttc"],
};
/// Medium only: the Light file adds 55 MB and no bolder face exists, so headings match the body.
const TRADITIONAL_CHINESE: SystemFaces = SystemFaces {
    language: "Chinese",
    family: "Heiti TC",
    paths: &["/System/Library/Fonts/STHeiti Medium.ttc"],
};

/// Colour emoji. 189 MB, so it is mapped rather than read: only the glyphs a PDF draws load.
const EMOJI: SystemFaces = SystemFaces {
    language: "emoji",
    family: "Apple Color Emoji",
    paths: &["/System/Library/Fonts/Apple Color Emoji.ttc"],
};

/// The system faces a note's text needs, primary script first. Japanese only when kana is at
/// least a fifth of its CJK characters, as in Japanese prose, so a stray '・' or 'ー' in a
/// Chinese note doesn't swap the Chinese face out. Japanese also loads Hiragino Sans GB for the
/// Simplified characters Hiragino Sans lacks (们, 这, 说); both Chinese faces cover kana.
fn system_faces_for(text: &str) -> Vec<&'static SystemFaces> {
    const SIMPLIFIED: &str = "们这个来时会说对为国学过还发问经么样开关见长电东车门马鱼语话请让认识记议论设试读谁调谈销现实应该进总结项";
    const TRADITIONAL: &str = "們這個來時會說對為國學過還發問經麼樣開關見長電東車門馬魚語話請讓認識記議論設試讀誰調談銷現實應該進總結項";
    let (mut kana, mut han, mut simplified, mut traditional, mut emoji) = (0, 0, 0, 0, false);
    for c in text.chars() {
        kana += usize::from(
            matches!(c, '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}'),
        );
        han += usize::from(
            matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'),
        );
        simplified += usize::from(SIMPLIFIED.contains(c));
        traditional += usize::from(TRADITIONAL.contains(c));
        // Pictographs and flags, symbols, arrows (↩), technical (⏰ ⌛), shapes (▶), and anything
        // asking for emoji presentation (FE0F) or drawn as a keycap (20E3).
        emoji |= matches!(c, '\u{1F000}'..='\u{1FAFF}' | '\u{2600}'..='\u{27BF}' | '\u{2B00}'..='\u{2BFF}'
            | '\u{2190}'..='\u{21FF}' | '\u{2300}'..='\u{23FF}' | '\u{25A0}'..='\u{25FF}'
            | '\u{FE0F}' | '\u{20E3}');
    }
    let chinese = if traditional > simplified {
        &TRADITIONAL_CHINESE
    } else {
        &SIMPLIFIED_CHINESE
    };
    let mut faces = match (kana, han) {
        (0, 0) => vec![],
        (kana, han) if kana * 5 >= kana + han => vec![&JAPANESE, &SIMPLIFIED_CHINESE],
        _ => vec![chinese],
    };
    if emoji {
        faces.push(&EMOJI);
    }
    faces
}

fn load(path: &str) -> Option<Bytes> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: the system font files sit on the read-only, signed system volume, so the mapping
    // can't change under us.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(Bytes::new(map))
}

/// `base` plus the given system faces, built once per base and face set. A missing font fails
/// the export in words rather than printing empty boxes.
fn with_system(
    faces: &[&'static SystemFaces],
    base: &'static Fonts,
) -> Result<&'static Fonts, crate::Error> {
    type Cache = Vec<((usize, Vec<&'static str>), &'static Fonts)>;
    static CACHE: Mutex<Cache> = Mutex::new(Vec::new());
    let key = (
        base as *const Fonts as usize,
        faces.iter().map(|f| f.family).collect::<Vec<_>>(),
    );
    let mut cache = CACHE.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some((_, fonts)) = cache.iter().find(|(cached, _)| *cached == key) {
        return Ok(fonts);
    }
    let mut fonts = base.0.clone();
    for face in faces {
        let found: Vec<Font> = face
            .paths
            .iter()
            .filter_map(|path| load(path))
            .flat_map(Font::iter)
            .filter(|font| font.info().family == face.family)
            .collect();
        if found.is_empty() {
            return Err(crate::Error::Fonts(format!(
                "This PDF has {} text, and the {} font it needs isn't on this computer.",
                face.language, face.family
            )));
        }
        fonts.extend(found);
    }
    let fonts: &'static Fonts = Box::leak(Box::new(book(fonts)));
    cache.push((key, fonts));
    Ok(fonts)
}

fn fonts_for(content: &str) -> Result<&'static Fonts, crate::Error> {
    let base = base_fonts(content)?;
    match system_faces_for(content).as_slice() {
        [] => Ok(base),
        faces => with_system(faces, base),
    }
}

/// Pretendard once it is here. Until then only a PDF with Korean text, which the built-in fonts
/// can't draw, waits for it (and fails fast when it can't arrive); any other PDF exports at once
/// in the built-in fonts while Pretendard downloads in the background.
fn base_fonts(content: &str) -> Result<&'static Fonts, crate::Error> {
    if let Some(fonts) = WITH_PRETENDARD.get() {
        return Ok(fonts);
    }
    let here = PRETENDARD
        .iter()
        .all(|asset| takeaway_asset_download::locate(asset).is_some());
    if here || has_hangul(content) {
        match with_pretendard() {
            Ok(fonts) => return Ok(fonts),
            Err(error) if has_hangul(content) => {
                return Err(crate::Error::Fonts(error.to_string()));
            }
            Err(_) => {}
        }
    }
    for asset in &PRETENDARD {
        takeaway_asset_download::prefetch(asset);
    }
    Ok(BUILT_IN.get_or_init(|| book(built_in())))
}

pub struct TypstWorld {
    source: Source,
    fonts: &'static Fonts,
}

impl TypstWorld {
    pub fn new(content: String) -> Result<Self, crate::Error> {
        let fonts = fonts_for(&content)?;
        let source = Source::detached(content);
        Ok(Self { source, fonts })
    }
}

impl World for TypstWorld {
    fn library(&self) -> &LazyHash<Library> {
        library()
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.fonts.1
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            Ok(self.source.clone())
        } else {
            Err(FileError::NotFound(id.vpath().as_rootless_path().into()))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        Err(FileError::NotFound(id.vpath().as_rootless_path().into()))
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.0.get(index).cloned()
    }

    fn today(&self, _offset: Option<i64>) -> Option<Datetime> {
        let now = chrono::Local::now();
        Datetime::from_ymd_hms(
            now.year(),
            now.month().try_into().ok()?,
            now.day().try_into().ok()?,
            now.hour().try_into().ok()?,
            now.minute().try_into().ok()?,
            now.second().try_into().ok()?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_text_is_detected_and_latin_is_not() {
        assert!(has_hangul("회의록"));
        assert!(has_hangul("ㄱ"));
        assert!(!has_hangul("Quarterly planning, café, नमस्ते"));
    }

    #[test]
    fn the_repository_copy_supplies_pretendard_without_a_download() {
        let fonts = fonts_for("회의록").unwrap();
        assert!(
            fonts
                .0
                .iter()
                .any(|font| font.info().family == "Pretendard")
        );
    }
    #[test]
    fn the_majority_script_picks_the_system_faces() {
        let families = |text: &str| {
            system_faces_for(text)
                .iter()
                .map(|f| f.family)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            families("議事録です"),
            ["Hiragino Sans", "Hiragino Sans GB"]
        );
        assert_eq!(families("ｶﾀｶﾅ"), ["Hiragino Sans", "Hiragino Sans GB"]);
        assert_eq!(families("我们下周开会讨论这个项目"), ["Hiragino Sans GB"]);
        assert_eq!(families("我們下週開會討論這個項目"), ["Heiti TC"]);
        // A stray katakana mark in Chinese no longer swaps in the Japanese face alone.
        assert_eq!(
            families("我们・下周开会讨论这个项目ー"),
            ["Hiragino Sans GB"]
        );
        assert_eq!(families("Done ✅"), ["Apple Color Emoji"]);
        assert!(families("Quarterly 회의록 नमस्ते").is_empty());
    }

    #[test]
    fn a_missing_system_font_fails_in_words() {
        static GONE: SystemFaces = SystemFaces {
            language: "Japanese",
            family: "Hiragino Sans",
            paths: &["/nonexistent/font.ttc"],
        };
        let base = BUILT_IN.get_or_init(|| book(built_in()));
        let error = with_system(&[&GONE], base).unwrap_err().to_string();
        assert!(error.contains("Hiragino Sans font it needs"), "{error}");
    }

    /// Every glyph of a note, heading, body and table, comes from a real face in the script's
    /// system family: glyph 0 is the empty box.
    /// (family, weight, italic, empty box) for every glyph the document draws.
    fn glyphs(world: &TypstWorld) -> Vec<(String, u16, bool, bool)> {
        use typst::layout::{Frame, FrameItem};
        fn walk(frame: &Frame, seen: &mut Vec<(String, u16, bool, bool)>) {
            for (_, item) in frame.items() {
                match item {
                    FrameItem::Group(group) => walk(&group.frame, seen),
                    FrameItem::Text(text) => {
                        let face = text.font.info();
                        let italic = face.variant.style != typst::text::FontStyle::Normal;
                        for glyph in &text.glyphs {
                            let weight = face.variant.weight.to_number();
                            seen.push((face.family.clone(), weight, italic, glyph.id == 0));
                        }
                    }
                    _ => {}
                }
            }
        }
        let document = typst::compile::<typst::layout::PagedDocument>(world)
            .output
            .unwrap();
        let mut seen = Vec::new();
        for page in &document.pages {
            walk(&page.frame, &mut seen);
        }
        seen
    }

    /// The full template (title, details, headings, bold, italic, code, a table, Hindi, and
    /// Korean once Pretendard is here) in the built-in faces and with Pretendard: no empty box,
    /// and only the families the template names.
    #[test]
    fn every_export_part_draws_in_the_embedded_faces() {
        let input = |md: &str| crate::ExportInput {
            enhanced_md: md.to_string(),
            memo_md: Some("Memo with *italic* and **bold** text.".into()),
            transcript: Some(crate::Transcript {
                items: vec![crate::TranscriptItem {
                    speaker: Some("Asha".into()),
                    text: "नमस्ते, let's start.".into(),
                }],
            }),
            metadata: Some(crate::ExportMetadata {
                title: "Quarterly planning".into(),
                created_at: "17 Dec 2026".into(),
                participants: vec!["Asha".into(), "Ben".into()],
                event_title: None,
                duration: Some("32 min".into()),
            }),
        };
        let latin = "## Next steps\n\n**Bold**, *italic*, ***both***, `inline code` and **`bold code`**.\n\n```rust\nfn main() {}\n```\n\n| Owner | Due |\n| --- | --- |\n| Ben | Friday |\n\nहिंदी में नोट्स।";
        let built_in = BUILT_IN.get_or_init(|| book(built_in()));
        let pretendard = with_pretendard().unwrap();
        for (fonts, md) in [
            (built_in, latin.to_string()),
            (pretendard, format!("{latin}\n\n회의록 요약입니다.")),
        ] {
            let world = TypstWorld {
                source: Source::detached(crate::typst::build_typst_content(&input(&md))),
                fonts,
            };
            let seen = glyphs(&world);
            assert!(seen.iter().all(|glyph| !glyph.3), "an empty box was drawn");
            for (family, ..) in &seen {
                assert!(
                    [
                        "Libertinus Serif",
                        "DejaVu Sans Mono",
                        "Noto Sans Devanagari",
                        "Pretendard"
                    ]
                    .contains(&family.as_str()),
                    "unexpected face {family}"
                );
            }
            let mono_bold = seen
                .iter()
                .any(|(f, w, ..)| f == "DejaVu Sans Mono" && *w >= 700);
            assert!(mono_bold, "bold code uses the bold mono face");
            if std::ptr::eq(fonts, built_in) {
                let italic = seen
                    .iter()
                    .any(|(f, _, i, _)| f == "Libertinus Serif" && *i);
                assert!(italic, "italic body before Pretendard arrives");
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn japanese_and_chinese_notes_draw_every_glyph_in_their_system_face() {
        for (family, bold, md) in SAMPLES {
            let content = crate::typst::build_typst_content(&crate::ExportInput {
                enhanced_md: md.to_string(),
                memo_md: None,
                transcript: None,
                metadata: None,
            });
            let world = TypstWorld::new(content).unwrap();
            let seen = glyphs(&world);
            assert!(
                seen.iter().all(|glyph| !glyph.3),
                "{family}: an empty box was drawn"
            );
            let weights: Vec<u16> = seen
                .iter()
                .filter(|(f, ..)| f == family)
                .map(|(_, w, ..)| *w)
                .collect();
            assert!(!weights.is_empty(), "{family} was not used");
            if *bold {
                assert!(
                    weights.iter().any(|w| *w >= 600) && weights.iter().any(|w| *w < 600),
                    "{family}: regular and bold"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) const SAMPLES: &[(&str, bool, &str)] = &[
        (
            "Hiragino Sans",
            true,
            "## 次のステップ\n\n来週までに見積書を送ります。会議は東京で行います。\n\n| 担当 | 期限 |\n| --- | --- |\n| 田中 | 金曜日 |\n| 佐藤 | 来月 |\n",
        ),
        (
            "Hiragino Sans GB",
            true,
            "## 下一步\n\n我们下周把报价单发给客户，会议在上海举行。\n\n| 负责人 | 截止日期 |\n| --- | --- |\n| 王伟 | 周五 |\n| 李娜 | 下个月 |\n",
        ),
        (
            "Heiti TC",
            false,
            "## 下一步\n\n我們下週把報價單發給客戶，會議在台北舉行。\n\n| 負責人 | 截止日期 |\n| --- | --- |\n| 陳志明 | 週五 |\n| 林美玲 | 下個月 |\n",
        ),
    ];
}

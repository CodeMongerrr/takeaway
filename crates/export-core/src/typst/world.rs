use std::sync::OnceLock;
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
    let mut fonts: Vec<Font> = typst_assets::fonts()
        .flat_map(|data| Font::iter(Bytes::new(data)))
        .collect();
    // Hindi and other Devanagari text; Pretendard has no Devanagari glyphs. Small, so it ships.
    const DEVANAGARI_REGULAR: &[u8] = include_bytes!("../../fonts/NotoSansDevanagari-Regular.ttf");
    const DEVANAGARI_BOLD: &[u8] = include_bytes!("../../fonts/NotoSansDevanagari-Bold.ttf");
    fonts.extend(Font::iter(Bytes::new(DEVANAGARI_REGULAR)));
    fonts.extend(Font::iter(Bytes::new(DEVANAGARI_BOLD)));
    fonts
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

/// Pretendard once it is here. Until then only a PDF with Korean text, which the built-in fonts
/// can't draw, waits for it (and fails fast when it can't arrive); any other PDF exports at once
/// in the built-in fonts while Pretendard downloads in the background.
fn fonts_for(content: &str) -> Result<&'static Fonts, crate::Error> {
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
}

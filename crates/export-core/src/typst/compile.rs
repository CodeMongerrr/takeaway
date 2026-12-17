use typst::layout::{Frame, FrameItem, PagedDocument};

use super::world::TypstWorld;

pub fn compile_to_pdf(content: &str) -> Result<Vec<u8>, crate::Error> {
    let world = TypstWorld::new(content.to_string())?;

    let document: PagedDocument = typst::compile(&world)
        .output
        .map_err(|errors| crate::Error::TypstCompile(format!("{:?}", errors)))?;
    // Typst draws a character no loaded font has as an empty box, without an error.
    let missing = missing_characters(&document);
    if !missing.is_empty() {
        return Err(crate::Error::Fonts(format!(
            "Some characters in this note, such as {missing}, have no font on this computer, so they can't go in a PDF."
        )));
    }

    let options = typst_pdf::PdfOptions::default();
    let pdf = typst_pdf::pdf(&document, &options)
        .map_err(|errors| crate::Error::TypstPdf(format!("{:?}", errors)))?;

    Ok(pdf)
}

/// Up to five distinct characters drawn as glyph 0, the empty box.
pub(crate) fn missing_characters(document: &PagedDocument) -> String {
    fn walk(frame: &Frame, out: &mut Vec<char>) {
        for (_, item) in frame.items() {
            match item {
                FrameItem::Group(group) => walk(&group.frame, out),
                FrameItem::Text(text) => {
                    for glyph in text.glyphs.iter().filter(|glyph| glyph.id == 0) {
                        let drawn = text.text.get(glyph.range()).unwrap_or_default();
                        for c in drawn.chars().filter(|c| !c.is_whitespace()) {
                            if !out.contains(&c) {
                                out.push(c);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for page in &document.pages {
        walk(&page.frame, &mut out);
    }
    out.into_iter().take(5).collect::<Vec<_>>().iter().map(char::to_string).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export(md: &str) -> Result<Vec<u8>, crate::Error> {
        compile_to_pdf(&crate::typst::build_typst_content(&crate::ExportInput {
            enhanced_md: md.into(),
            memo_md: None,
            transcript: None,
            metadata: None,
        }))
    }

    /// Braille has no font here (Typst's math font used to cover it): the export now says so
    /// instead of succeeding with empty boxes.
    #[test]
    fn a_character_no_font_has_fails_the_export_in_words() {
        let error = export("Notes ⠓⠑⠇⠇⠕").unwrap_err().to_string();
        assert!(error.contains("⠓") && error.contains("can't go in a PDF"), "{error}");
        assert!(export("Plain notes, café, नमस्ते").is_ok());
    }

    /// A Chinese note with one katakana mark printed common Simplified characters as boxes and
    /// still reported success.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_chinese_note_with_a_stray_kana_mark_draws_every_character() {
        export("## 下一步\n\n我们・下周把报价单发给客户，这个会议说了ー认识。").unwrap();
        export("## 次のステップ\n\n来週までに見積書を送ります。我们这说认识话语东电为对时。").unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn emoji_draw_in_the_system_emoji_font() {
        export("## Done ✅\n\nShipped 🎉 and reviewed 👍").unwrap();
    }
}

/// Pasted "𝐛𝐨𝐥𝐝" or "𝘪𝘵𝘢𝘭𝘪𝘤" letters (Mathematical Alphanumeric Symbols) and letterlike
/// symbols such as ℒ have no glyph in the export fonts, so the PDF would be refused: each becomes
/// the plain letter its compatibility form names. Only one-letter results fold, so ™ and ℃ stay.
pub(super) fn fold_styled_letters(s: &str) -> std::borrow::Cow<'_, str> {
    use unicode_normalization::UnicodeNormalization;
    let styled = |c: char| matches!(c, '\u{1D400}'..='\u{1D7FF}' | '\u{2100}'..='\u{214F}');
    if !s.chars().any(styled) {
        return s.into();
    }
    s.chars()
        .map(|c| {
            if !styled(c) {
                return c;
            }
            let mut plain = std::iter::once(c).nfkc();
            match (plain.next(), plain.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect::<String>()
        .into()
}

pub(super) fn escape_typst_string(s: &str) -> String {
    fold_styled_letters(s)
        .replace('\\', "\\\\")
        .replace('#', "\\#")
        .replace('$', "\\$")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace('<', "\\<")
        .replace('>', "\\>")
        .replace('@', "\\@")
        .replace('*', "\\*")
        .replace('_', "\\_")
        .replace('`', "\\`")
        // `//` opens a comment in markup (`/*` can't occur, `*` is escaped above). A bare URL
        // keeps its literal `://`, which Typst reads as a link before any comment.
        .replace("//", "\\/\\/")
        .replace("http:\\/\\/", "http://")
        .replace("https:\\/\\/", "https://")
}

pub(super) fn escape_typst_literal(s: &str) -> String {
    fold_styled_letters(s)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        // `#` interpolates inside quoted strings; the unicode escape is a
        // literal hash in the rendered output.
        .replace('#', "\\u{23}")
}

pub(super) fn escape_typst_string(s: &str) -> String {
    s.replace('\\', "\\\\")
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
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        // `#` interpolates inside quoted strings; the unicode escape is a
        // literal hash in the rendered output.
        .replace('#', "\\u{23}")
}

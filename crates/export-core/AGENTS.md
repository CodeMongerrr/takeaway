# export-core

Turns a note into Markdown or a PDF, using Typst for the PDF.

## Key places

- `src/export.rs`, `src/types.rs`: the public API.
- `src/typst/`: `compile.rs` (the build), `content.rs` (the document and its font fallbacks) and `world.rs` (the font book).
- `fonts/`: the bundled fonts and their licence files.

## Traps

- A new font needs its licence file and a record in `licenses/` and `THIRD_PARTY_NOTICES.md`.
- A script without a fallback renders as boxes. Add the script's font to the fallback list in `content.rs` together with the font file.
- Keep the PDF free of metadata that names the person or the machine.

## How to test

- `cargo test --locked -p export-core`
- One test: `cargo test --locked -p export-core <name>`

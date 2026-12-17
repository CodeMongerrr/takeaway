use super::world::TypstWorld;

pub fn compile_to_pdf(content: &str) -> Result<Vec<u8>, crate::Error> {
    let world = TypstWorld::new(content.to_string())?;

    let document = typst::compile(&world)
        .output
        .map_err(|errors| crate::Error::TypstCompile(format!("{:?}", errors)))?;

    let options = typst_pdf::PdfOptions::default();
    let pdf = typst_pdf::pdf(&document, &options)
        .map_err(|errors| crate::Error::TypstPdf(format!("{:?}", errors)))?;

    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use typst::{
        layout::{Frame, FrameItem, PagedDocument},
        model::Destination,
    };

    use crate::{ExportInput, ExportMetadata, Transcript, TranscriptItem};

    fn text_of(frame: &Frame, out: &mut String, links: &mut Vec<String>) {
        for (_, item) in frame.items() {
            match item {
                FrameItem::Group(group) => text_of(&group.frame, out, links),
                FrameItem::Text(text) => out.push_str(&text.text),
                FrameItem::Link(Destination::Url(url), _) => links.push(url.to_string()),
                _ => {}
            }
        }
    }

    #[test]
    fn slashes_keep_the_text_after_them() {
        let input = ExportInput {
            metadata: Some(ExportMetadata {
                title: "Q3 // planning /* draft".to_string(),
                created_at: "Friday".to_string(),
                participants: vec![],
                event_title: None,
                duration: None,
            }),
            memo_md: Some("Owner: Sam // follow up Friday".to_string()),
            enhanced_md: "Docs at https://example.com/a/b and a // b".to_string(),
            transcript: Some(Transcript {
                items: vec![TranscriptItem {
                    speaker: Some("Sam".to_string()),
                    text: "see /* this part */ and a // b".to_string(),
                }],
            }),
        };
        let world = super::TypstWorld::new(super::super::build_typst_content(&input)).unwrap();
        let document: PagedDocument = typst::compile(&world).output.unwrap();
        let (mut text, mut links) = (String::new(), Vec::new());
        for page in &document.pages {
            text_of(&page.frame, &mut text, &mut links);
        }
        // A bare URL still turns into a link.
        assert!(
            links.iter().any(|url| url == "https://example.com/a/b"),
            "no link in {links:?}"
        );
        let text: String = text.split_whitespace().collect();
        for needle in [
            "Q3//planning/*draft",
            "Owner:Sam//followupFriday",
            "https://example.com/a/b",
            "anda//b",
            "see/*thispart*/anda//b",
        ] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }
    }
}

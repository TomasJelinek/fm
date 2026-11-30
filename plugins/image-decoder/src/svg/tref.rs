//! Bounded `tref` lookups, before usvg converts the document.
//!
//! usvg 0.48.1 resolves a `tref` while it builds its own tree from the XML
//! (`resolve_tref_text` in `parser/svgtree/text.rs`): it searches the whole document in
//! document order for the first node with the referenced ID, then collects the character
//! data of that element's descendants. The two walks together visit each node of the
//! document at most once, so one lookup costs at most the document's nodes. usvg makes the
//! lookup every time it builds the `tref`: once where it stands, and again each time it
//! builds a `use` that copies it or an ancestor, also inside definitions that are never
//! drawn. 50,000 `tref` elements that copy an empty element at the end of an 850 KB
//! document took 5.8 s; the copies are empty, so the text layout bound does not see them.
//!
//! This pass takes the builds of each `tref` that has an `href` (`builds`, which
//! over-approximates them), charges every build the document's nodes and refuses a
//! document over `MAX_TREF_LOOKUP`.
use super::{builds::Builds, document::limit};
use resvg::usvg::roxmltree::{Document, Node};
use std::io;

/// Most `tref` lookup steps: builds of `tref` elements times the document's nodes. One
/// step, a node visited by usvg's search, took 0.7 to 2.3 ns here (50,000 lookups in a
/// document of 50,000 nodes took 5.8 s), so 2^28 steps is at most about 0.6 s. That still
/// allows a thousand `tref` builds in a document of 262,144 nodes, the parser's limit;
/// `tref` is deprecated and real documents have a few.
pub(super) const MAX_TREF_LOOKUP: u64 = 1 << 28;

/// Refuse a document whose `tref` lookups exceed `MAX_TREF_LOOKUP`.
pub(super) fn check(document: &Document<'_>, builds: &Builds) -> io::Result<()> {
    let lookups = lookups(document, builds);
    let nodes = document.descendants().count() as u64;
    if lookups.saturating_mul(nodes) > MAX_TREF_LOOKUP {
        return Err(limit(format!(
            "This SVG's tref elements need more than {MAX_TREF_LOOKUP} lookup steps (copies \
             times document nodes), the limit for SVG images."
        )));
    }
    Ok(())
}

/// How many times usvg can build a `tref` with an `href`, summed over the document.
fn lookups(document: &Document<'_>, builds: &Builds) -> u64 {
    document
        .descendants()
        .filter(|node| node.has_tag_name("tref") && has_href(*node))
        .fold(0u64, |total, tref| {
            total.saturating_add(builds.all[tref.id().get_usize()])
        })
}

/// usvg looks a `tref` up by its `xlink:href`, or else its `href`.
fn has_href(node: Node<'_, '_>) -> bool {
    node.attributes()
        .any(|attribute| attribute.name() == "href")
}

#[cfg(test)]
mod tests {
    fn lookups(body: &str) -> u64 {
        let mut found = 0;
        crate::svg::builds::tests::with_builds(body, |document, builds| {
            found = super::lookups(document, builds);
        });
        found
    }

    #[test]
    fn every_build_of_a_tref_counts_also_in_unused_definitions() {
        assert_eq!(lookups(r##"<text><tref/><tref href="#a"/></text>"##), 1);
        assert_eq!(lookups(r##"<text><tref xlink:href="#a"/></text>"##), 1);
        // Two uses of a group with three uses of the text: 1 + 3 + 2 * 3 builds.
        let nested = r##"<defs><text id="t"><tref href="#a"/></text><g id="g"><use href="#t"/><use href="#t"/><use href="#t"/></g></defs><use href="#g"/><use href="#g"/>"##;
        assert_eq!(lookups(nested), 10);
        // A use of an ancestor builds the tref again; a repeated ID counts every element.
        let repeated =
            r##"<g id="x"><text><tref href="#a"/></text></g><g id="x"/><use href="#x"/>"##;
        assert_eq!(lookups(repeated), 2);
    }
}

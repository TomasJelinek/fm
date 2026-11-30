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
//! This pass counts how often usvg can build each `tref` that has an `href`, charges every
//! build the document's nodes and refuses a document over `MAX_TREF_LOOKUP`. The count
//! over-approximates: every element is built once for its parent's builds plus once for
//! each build of every `use` that refers to its ID, whatever the namespaces, repeated IDs
//! or usvg's own skipping. An element that a `use` cycle can reach (usvg skips the cycle
//! or fails at its nesting limit) counts as built without bound.
use super::{
    document::limit,
    references::{Href, href},
};
use resvg::usvg::roxmltree::{Document, Node};
use std::{collections::HashMap, io};

/// Most `tref` lookup steps: builds of `tref` elements times the document's nodes. One
/// step, a node visited by usvg's search, took 0.7 to 2.3 ns here (50,000 lookups in a
/// document of 50,000 nodes took 5.8 s), so 2^28 steps is at most about 0.6 s. That still
/// allows a thousand `tref` builds in a document of 262,144 nodes, the parser's limit;
/// `tref` is deprecated and real documents have a few.
pub(super) const MAX_TREF_LOOKUP: u64 = 1 << 28;

/// Refuse a document whose `tref` lookups exceed `MAX_TREF_LOOKUP`. `ids` maps every ID
/// to the elements that have it.
pub(super) fn check<'a, 'input>(
    document: &'a Document<'input>,
    ids: &HashMap<&'a str, Vec<Node<'a, 'input>>>,
) -> io::Result<()> {
    let lookups = lookups(document, ids);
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
fn lookups<'a, 'input>(
    document: &'a Document<'input>,
    ids: &HashMap<&'a str, Vec<Node<'a, 'input>>>,
) -> u64 {
    let trefs: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("tref") && has_href(*node))
        .collect();
    if trefs.is_empty() {
        return 0;
    }
    // Builds flow from an element to its children and from a `use` to its targets. The
    // flow is counted in topological order (Kahn), so a long chain of `use` elements needs
    // no recursion; elements left with unresolved inputs sit on or below a cycle.
    let count = document.descendants().count();
    let mut inputs = vec![0u32; count];
    let mut targets: HashMap<usize, &[Node<'a, 'input>]> = HashMap::new();
    for node in document.descendants().filter(Node::is_element) {
        if node.parent_element().is_some() {
            inputs[node.id().get_usize()] += 1;
        }
        if node.has_tag_name("use")
            && let Some(Href::Local(id)) = href(node)
            && let Some(found) = ids.get(id)
        {
            targets.insert(node.id().get_usize(), found);
            for target in found {
                let input = &mut inputs[target.id().get_usize()];
                *input = input.saturating_add(1);
            }
        }
    }
    let mut builds = vec![0u64; count];
    let mut done = vec![false; count];
    let root = document.root_element();
    builds[root.id().get_usize()] = 1;
    let mut ready = Vec::new();
    if inputs[root.id().get_usize()] == 0 {
        ready.push(root);
    }
    while let Some(node) = ready.pop() {
        let index = node.id().get_usize();
        done[index] = true;
        let own = builds[index];
        let referred = targets.get(&index).copied().unwrap_or_default();
        for next in node
            .children()
            .filter(Node::is_element)
            .chain(referred.iter().copied())
        {
            let next_index = next.id().get_usize();
            builds[next_index] = builds[next_index].saturating_add(own);
            inputs[next_index] -= 1;
            if inputs[next_index] == 0 {
                ready.push(next);
            }
        }
    }
    trefs.iter().fold(0u64, |total, tref| {
        let index = tref.id().get_usize();
        total.saturating_add(if done[index] { builds[index] } else { u64::MAX })
    })
}

/// usvg looks a `tref` up by its `xlink:href`, or else its `href`.
fn has_href(node: Node<'_, '_>) -> bool {
    node.attributes()
        .any(|attribute| attribute.name() == "href")
}

#[cfg(test)]
mod tests {
    use resvg::usvg::roxmltree::Document;

    fn lookups(body: &str) -> u64 {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#
        );
        let document = Document::parse(&svg).unwrap();
        let mut ids: std::collections::HashMap<_, Vec<_>> = std::collections::HashMap::new();
        for node in document.descendants() {
            if let Some(id) = node.attribute("id") {
                ids.entry(id).or_default().push(node);
            }
        }
        super::lookups(&document, &ids)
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
        // Doubling at each of 70 levels saturates instead of overflowing.
        let mut chain = String::from(r##"<g id="l0"><text><tref href="#a"/></text></g>"##);
        for level in 1..70 {
            let below = level - 1;
            chain.push_str(&format!(
                r##"<g id="l{level}"><use href="#l{below}"/><use href="#l{below}"/></g>"##
            ));
        }
        assert_eq!(lookups(&format!("<defs>{chain}</defs>")), u64::MAX);
    }

    #[test]
    fn a_tref_that_a_use_cycle_reaches_counts_without_bound() {
        let cycle = r##"<g id="g"><use href="#g"/><text><tref href="#a"/></text></g>"##;
        assert_eq!(lookups(cycle), u64::MAX);
        // A cycle elsewhere leaves other trefs counted exactly.
        let apart = r##"<g id="g"><use href="#g"/></g><text><tref href="#a"/></text>"##;
        assert_eq!(lookups(apart), 1);
    }
}

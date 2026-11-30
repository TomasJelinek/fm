//! How often usvg builds each element of the document into its own tree.
//!
//! Before converting, usvg 0.48.1 builds its own tree from the XML
//! (`parser/svgtree/parse.rs`): every known SVG element where it stands, and the target of
//! every `use` again under that `use` (`parse_svg_use_element`), wherever the `use` stands.
//! A `use` inside definitions that are never drawn is built too, so `use` elements that
//! double their target at each of 17 levels of an unused `defs` built 131,072 copies of a
//! `text` of 4,000 letters from a 5 KB file (0.9 s, 560 MiB). usvg's own limit, a million
//! nodes, does not bound the bytes each copy keeps.
//!
//! The reference walk counts the builds it reaches: elements drawn where they stand and
//! everything a `use` it reaches copies, but not the content of a definition reached where
//! it stands. This pass counts every build in topological order (Kahn), so a long chain of
//! `use` elements needs no recursion, and separates the builds that the walk does not
//! reach ("hidden"). It over-approximates where usvg skips content (text children other
//! than text content, a `use` element's own children, repeated IDs).
use super::references::{Href, definition, href, known};
use resvg::usvg::roxmltree::{Document, Node};
use std::collections::HashMap;

/// Builds per element, indexed by node ID.
pub(super) struct Builds {
    /// Every build of the element.
    pub(super) all: Vec<u64>,
    /// The builds that the reference walk does not reach.
    pub(super) hidden: Vec<u64>,
}

/// Count the builds of every element. `ids` maps every ID to the elements that have it.
/// Fails with a `use` element on a cycle of references, whose builds have no bound.
pub(super) fn count<'a, 'input>(
    document: &'a Document<'input>,
    ids: &HashMap<&'a str, Vec<Node<'a, 'input>>>,
) -> Result<Builds, Node<'a, 'input>> {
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
    // Builds that the walk reaches where the element stands (as a child), through a
    // `use`, and builds it does not reach.
    let mut placed = vec![0u64; count];
    let mut copied = vec![0u64; count];
    let mut hidden = vec![0u64; count];
    let root = document.root_element();
    placed[root.id().get_usize()] = 1;
    let mut ready = Vec::new();
    if inputs[root.id().get_usize()] == 0 {
        ready.push(root);
    }
    let mut done = vec![false; count];
    while let Some(node) = ready.pop() {
        let index = node.id().get_usize();
        done[index] = true;
        // usvg drops unknown elements with their content.
        let (placed_here, copied_here, hidden_here) = match known(node) {
            Some(_) => (placed[index], copied[index], hidden[index]),
            None => (0, 0, 0),
        };
        // The walk stops at a definition where it stands and enters it where it is used.
        let (walked, unwalked) = if known(node).is_some_and(definition) {
            (copied_here, hidden_here.saturating_add(placed_here))
        } else {
            (placed_here.saturating_add(copied_here), hidden_here)
        };
        for child in node.children().filter(Node::is_element) {
            let child_index = child.id().get_usize();
            placed[child_index] = placed[child_index].saturating_add(walked);
            hidden[child_index] = hidden[child_index].saturating_add(unwalked);
            inputs[child_index] -= 1;
            if inputs[child_index] == 0 {
                ready.push(child);
            }
        }
        for &target in targets.get(&index).copied().unwrap_or_default() {
            let target_index = target.id().get_usize();
            copied[target_index] =
                copied[target_index].saturating_add(placed_here.saturating_add(copied_here));
            hidden[target_index] = hidden[target_index].saturating_add(hidden_here);
            inputs[target_index] -= 1;
            if inputs[target_index] == 0 {
                ready.push(target);
            }
        }
    }
    // Every cycle passes through a `use`: parent links alone form a tree.
    if let Some(node) = document
        .descendants()
        .find(|node| node.is_element() && !done[node.id().get_usize()] && node.has_tag_name("use"))
    {
        return Err(node);
    }
    let all = (0..count)
        .map(|index| {
            placed[index]
                .saturating_add(copied[index])
                .saturating_add(hidden[index])
        })
        .collect();
    Ok(Builds { all, hidden })
}

#[cfg(test)]
pub(super) mod tests {
    use resvg::usvg::roxmltree::Document;
    use std::collections::HashMap;

    /// Run `check` on the builds of an SVG document with `body`, which has no cycle.
    pub(in crate::svg) fn with_builds(
        body: &str,
        mut check: impl FnMut(&Document<'_>, &super::Builds),
    ) {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#
        );
        let document = Document::parse(&svg).unwrap();
        let mut ids: HashMap<_, Vec<_>> = HashMap::new();
        for node in document.descendants() {
            if let Some(id) = node.attribute("id") {
                ids.entry(id).or_default().push(node);
            }
        }
        let builds = super::count(&document, &ids).expect("no cycle");
        check(&document, &builds);
    }

    fn of_x(body: &str) -> (u64, u64) {
        let mut found = (0, 0);
        with_builds(body, |document, builds| {
            let x = document
                .descendants()
                .find(|node| node.attribute("id") == Some("x"))
                .unwrap()
                .id()
                .get_usize();
            found = (builds.all[x], builds.hidden[x]);
        });
        found
    }

    #[test]
    fn builds_through_unused_definitions_are_hidden_from_the_walk() {
        // Drawn where it stands and through two drawn uses.
        assert_eq!(
            of_x(r##"<rect id="x"/><use href="#x"/><use href="#x"/>"##),
            (3, 0)
        );
        // In `defs`: its own build is hidden, the uses that the walk reaches are not.
        assert_eq!(
            of_x(r##"<defs><rect id="x"/></defs><use href="#x"/>"##),
            (2, 1)
        );
        // A symbol's content where it stands is hidden; through a use it is walked.
        assert_eq!(
            of_x(r##"<symbol id="s"><rect id="x"/></symbol><use href="#s"/>"##),
            (2, 1)
        );
        // Uses inside an unused group in `defs` are all hidden: 1 + 3 + 2 * 3 builds.
        let nested = r##"<defs><rect id="x"/><g id="g"><use href="#x"/><use href="#x"/><use href="#x"/></g><g><use href="#g"/><use href="#g"/></g></defs>"##;
        assert_eq!(of_x(nested), (10, 10));
        // Unknown elements are dropped with their content.
        assert_eq!(
            of_x(r##"<foreignObject><rect id="x"/></foreignObject>"##),
            (0, 0)
        );
        // Doubling at each of 70 levels saturates instead of overflowing.
        let mut chain = String::from(r##"<rect id="x"/><g id="l0"><use href="#x"/></g>"##);
        for level in 1..70 {
            let below = level - 1;
            chain.push_str(&format!(
                r##"<g id="l{level}"><use href="#l{below}"/><use href="#l{below}"/></g>"##
            ));
        }
        assert_eq!(of_x(&format!("<defs>{chain}</defs>")), (u64::MAX, u64::MAX));
    }

    #[test]
    fn a_use_cycle_is_found_even_in_unused_definitions() {
        for body in [
            r##"<defs><g id="g"><use id="u" href="#g"/></g></defs>"##,
            r##"<g id="a"><use id="u" href="#b"/></g><g id="b"><use href="#a"/></g>"##,
        ] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            let document = Document::parse(&svg).unwrap();
            let mut ids: HashMap<_, Vec<_>> = HashMap::new();
            for node in document.descendants() {
                if let Some(id) = node.attribute("id") {
                    ids.entry(id).or_default().push(node);
                }
            }
            let node = super::count(&document, &ids).err().expect("a cycle");
            assert_eq!(node.attribute("id"), Some("u"));
        }
    }
}

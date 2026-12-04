//! CommonMark HTML blocks render as an inert document fragment: the inline allowlist,
//! block structure (paragraphs, headings, lists, quotes, code, rules and tables),
//! collapsed whitespace and decoded character references. Nothing is executed or
//! fetched; `<script>`, `<style>` and `<textarea>` blocks keep their source text.
use midnight_plugin_sdk::api::{document::*, viewer::*};
use midnight_viewer_markdown::{
    decode::{Encoding, decode},
    markdown::render,
};

fn page(input: &str) -> DocumentPage {
    let decoded = decode(
        input.as_bytes(),
        0,
        Encoding::Utf8,
        true,
        65536,
        usize::MAX,
        || false,
    )
    .unwrap();
    let page = render(&decoded, 1, true, || false).unwrap();
    use midnight_plugin_sdk::api::codec::Model;
    page.validate().unwrap();
    page
}

/// Kind, depth and displayed text of each block.
fn blocks(input: &str) -> Vec<(u16, u8, String)> {
    page(input)
        .blocks
        .into_iter()
        .map(|block| (block.kind, block.depth, block.text.text))
        .collect()
}

fn b(kind: u16, depth: u8, text: &str) -> (u16, u8, String) {
    (kind, depth, text.to_owned())
}

fn links(page: &DocumentPage) -> Vec<(String, String)> {
    page.blocks
        .iter()
        .flat_map(|block| {
            block.links.iter().map(|link| {
                (
                    block.text.text[link.start as usize..link.end as usize].to_owned(),
                    link.target.clone(),
                )
            })
        })
        .collect()
}

/// The text, role and flags of each styled run of a block.
fn styled(block: &Block) -> Vec<(String, u16, u8)> {
    block
        .text
        .spans
        .iter()
        .map(|span| {
            (
                block.text.text[span.start as usize..span.end as usize].to_owned(),
                span.role,
                span.flags,
            )
        })
        .collect()
}

#[test]
fn layout_markup_is_hidden_and_formatting_tags_style_the_text() {
    let page = page("<div align=\"center\">\n  <b>bold</b> and <i>italic</i>\n</div>\n");
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].kind, BLOCK_PARAGRAPH);
    assert_eq!(page.blocks[0].text.text, "bold and italic");
    assert_eq!(
        styled(&page.blocks[0]),
        [
            ("bold".into(), STYLE_PLAIN, 1),
            ("italic".into(), STYLE_PLAIN, 2)
        ]
    );
    // Each displayed word maps onto its source.
    let anchor = |text_offset| {
        page.blocks[0]
            .text
            .anchors
            .iter()
            .find(|anchor| anchor.text_offset == text_offset)
            .map(|anchor| anchor.source_offset)
    };
    let source = "<div align=\"center\">\n  <b>bold</b> and <i>italic</i>\n</div>\n";
    assert_eq!(anchor(0), Some(source.find("bold").unwrap() as u64));
    // At a boundary where markup was removed the earlier source position is
    // kept; the scalars after it map exactly.
    assert_eq!(anchor(10), Some(source.find("italic").unwrap() as u64 + 1));
}

#[test]
fn a_centred_logo_and_badges_become_links_and_comments_are_hidden() {
    let input = "<!-- logo -->\n<p align=\"center\">\n  <a href=\"https://example.org\"><img src=\"logo.png\" alt=\"Logo\" width=\"120\"></a>\n</p>\n\n<p>\n<img src=\"https://ci.example/badge.svg\" alt=\"CI\">\n<img src=\"docs/shot.png\">\n</p>\n";
    let page = page(input);
    assert_eq!(
        page.blocks
            .iter()
            .map(|block| block.text.text.as_str())
            .collect::<Vec<_>>(),
        ["Logo", "CI shot.png"]
    );
    assert_eq!(
        links(&page),
        [
            ("Logo".into(), "https://example.org".into()),
            ("CI".into(), "https://ci.example/badge.svg".into()),
            ("shot.png".into(), "docs/shot.png".into()),
        ]
    );
    // A block of nothing but a comment shows nothing.
    assert!(blocks("<!--\nhidden\n-->\n").is_empty());
}

#[test]
fn headings_paragraphs_and_details() {
    assert_eq!(
        blocks(
            "<h1 align=\"center\">Project &amp; Co</h1>\n<p>First</p><p>Second\nline</p>\n<details>\n<summary>More</summary>\n\nInside **Markdown**\n\n</details>\n"
        ),
        [
            b(BLOCK_HEADING, 0, "Project & Co"),
            b(BLOCK_PARAGRAPH, 0, "First"),
            b(BLOCK_PARAGRAPH, 0, "Second line"),
            b(BLOCK_PARAGRAPH, 0, "More"),
            b(BLOCK_PARAGRAPH, 0, "Inside Markdown"),
        ]
    );
    let page = page("<h3>Third</h3>\n");
    assert_eq!(page.blocks[0].heading_level, 3);
}

#[test]
fn whitespace_collapses_and_references_decode_outside_pre() {
    assert_eq!(
        blocks("<p>\n  many    spaces\n\tand lines\n</p>\n"),
        [b(BLOCK_PARAGRAPH, 0, "many spaces and lines")]
    );
    assert_eq!(
        blocks("<p>&copy; 2026&nbsp;Example &lt;tag&gt; &#x41;&#66; &bogus; & more</p>\n"),
        [b(
            BLOCK_PARAGRAPH,
            0,
            "© 2026\u{a0}Example <tag> AB &bogus; & more"
        )]
    );
    // No Markdown is parsed inside an HTML block, as CommonMark specifies.
    assert_eq!(
        blocks("<div>\n*not emphasis* `not code`\n</div>\n"),
        [b(BLOCK_PARAGRAPH, 0, "*not emphasis* `not code`")]
    );
}

#[test]
fn pre_keeps_its_lines_as_a_code_block() {
    let page = page("<pre>\n  let x = 1;\n  if x &lt; 2 { <b>go</b>() }\n</pre>\n");
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].kind, BLOCK_CODE);
    assert_eq!(
        page.blocks[0].text.text,
        "  let x = 1;\n  if x < 2 { go() }\n"
    );
}

#[test]
fn lists_quotes_and_rules() {
    assert_eq!(
        blocks(
            "<ul>\n  <li>One</li>\n  <li>Two <code>x</code>\n    <ol start=\"3\"><li>Three</li><li>Four</ol>\n  </li>\n</ul>\n<hr>\n<blockquote>Quoted <em>text</em></blockquote>\n"
        ),
        [
            b(BLOCK_LIST_ITEM, 1, "One"),
            b(BLOCK_LIST_ITEM, 1, "Two x"),
            b(BLOCK_PARAGRAPH, 2, "3. Three"),
            b(BLOCK_PARAGRAPH, 2, "4. Four"),
            b(BLOCK_RULE, 0, ""),
            b(BLOCK_QUOTE, 1, "Quoted text"),
        ]
    );
    // An item left open closes with the next item or its list; what the block
    // opened closes with it.
    assert_eq!(
        blocks("<ul><li>a<li>b</ul>\n\nAfter\n"),
        [
            b(BLOCK_LIST_ITEM, 1, "a"),
            b(BLOCK_LIST_ITEM, 1, "b"),
            b(BLOCK_PARAGRAPH, 0, "After"),
        ]
    );
    assert_eq!(
        blocks("<ul>\n<li>open\n\nAfter\n"),
        [
            b(BLOCK_LIST_ITEM, 1, "open"),
            b(BLOCK_PARAGRAPH, 0, "After")
        ]
    );
}

#[test]
fn tables_become_table_rows_with_the_first_rows_columns() {
    let input = "<table>\n  <tr><th>Name</th><th align=\"right\">Count</th></tr>\n  <tr><td>alpha</td><td>1</td><td>extra</td></tr>\n  <tr><td><b>beta</b><br>two</td></tr>\n</table>\n";
    let page = page(input);
    let rows: Vec<_> = page
        .blocks
        .iter()
        .map(|block| {
            let table = block.table.as_ref().unwrap();
            let cells: Vec<_> = table
                .cells
                .iter()
                .map(|cell| {
                    (
                        &block.text.text[cell.start as usize..cell.end as usize],
                        cell.alignment,
                    )
                })
                .collect();
            (table.header, cells)
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                true,
                vec![("Name", TABLE_ALIGN_LEFT), ("Count", TABLE_ALIGN_RIGHT)]
            ),
            // A cell past the first row's columns joins the last cell.
            (
                false,
                vec![("alpha", TABLE_ALIGN_LEFT), ("1 extra", TABLE_ALIGN_LEFT)]
            ),
            // A short row gets empty cells; a line break in a cell is a space.
            (
                false,
                vec![("beta two", TABLE_ALIGN_LEFT), ("", TABLE_ALIGN_LEFT)]
            ),
        ]
    );
    assert_eq!(page.blocks[1].text.text, "alpha\t1 extra");
    assert_eq!(styled(&page.blocks[2]), [("beta".into(), STYLE_PLAIN, 1)]);
    // A table without <th> has no header row; a second table right after it starts
    // a table of its own.
    let page = self::page(
        "<table><tr><td>a</td></tr></table>\n<table><tr><td>b</td><td>c</td></tr></table>\n",
    );
    let headers: Vec<_> = page
        .blocks
        .iter()
        .map(|block| block.table.as_ref().unwrap().header)
        .collect();
    assert_eq!(headers, [false, true]);
}

#[test]
fn unknown_tags_stay_literal_and_scripts_keep_their_source() {
    assert_eq!(
        blocks("<div><iframe src=\"https://example.org\"></iframe> after</div>\n"),
        [b(
            BLOCK_PARAGRAPH,
            0,
            "<iframe src=\"https://example.org\"></iframe> after"
        )]
    );
    assert_eq!(
        blocks("<script>\nalert(1)\n</script>\n\n<style>p { color: red }</style>\n"),
        [
            b(BLOCK_CODE, 0, "<script>\nalert(1)\n</script>\n"),
            b(BLOCK_CODE, 0, "<style>p { color: red }</style>\n"),
        ]
    );
}

#[test]
fn html_blocks_inside_lists_and_quotes_keep_their_container() {
    assert_eq!(
        blocks("1. <div>\n   <b>first</b>\n   </div>\n2. next\n\n> <p>quoted\n> html</p>\n"),
        [
            b(BLOCK_PARAGRAPH, 1, "1. first"),
            b(BLOCK_PARAGRAPH, 1, "2. next"),
            b(BLOCK_QUOTE, 1, "quoted html"),
        ]
    );
}

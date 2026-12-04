use super::*;

fn links(text: &str) -> Vec<(&str, String)> {
    autolinks(text)
        .into_iter()
        .map(|(range, target)| (&text[range], target))
        .collect()
}

/// GFM spec section 6.9, extended www and URL autolinks.
#[test]
fn extended_www_and_url_autolinks_follow_the_gfm_examples() {
    assert_eq!(
        links("www.commonmark.org"),
        [("www.commonmark.org", "http://www.commonmark.org".into())]
    );
    assert_eq!(
        links("Visit www.commonmark.org/help for more information."),
        [(
            "www.commonmark.org/help",
            "http://www.commonmark.org/help".into()
        )]
    );
    assert_eq!(
        links("Visit www.commonmark.org."),
        [("www.commonmark.org", "http://www.commonmark.org".into())]
    );
    assert_eq!(
        links("Visit www.commonmark.org/a.b."),
        [(
            "www.commonmark.org/a.b",
            "http://www.commonmark.org/a.b".into()
        )]
    );
    assert_eq!(
        links("www.google.com/search?q=Markup+(business)"),
        [(
            "www.google.com/search?q=Markup+(business)",
            "http://www.google.com/search?q=Markup+(business)".into()
        )]
    );
    assert_eq!(
        links("www.google.com/search?q=Markup+(business)))"),
        [(
            "www.google.com/search?q=Markup+(business)",
            "http://www.google.com/search?q=Markup+(business)".into()
        )]
    );
    assert_eq!(
        links("(www.google.com/search?q=Markup+(business))"),
        [(
            "www.google.com/search?q=Markup+(business)",
            "http://www.google.com/search?q=Markup+(business)".into()
        )]
    );
    assert_eq!(
        links("www.google.com/search?q=commonmark&hl;"),
        [(
            "www.google.com/search?q=commonmark",
            "http://www.google.com/search?q=commonmark".into()
        )]
    );
    assert_eq!(
        links("www.commonmark.org/he<lp"),
        [(
            "www.commonmark.org/he",
            "http://www.commonmark.org/he".into()
        )]
    );
    assert_eq!(
        links(
            "http://commonmark.org\n\n(Visit https://encrypted.google.com/search?q=Markup+(business))"
        ),
        [
            ("http://commonmark.org", "http://commonmark.org".into()),
            (
                "https://encrypted.google.com/search?q=Markup+(business)",
                "https://encrypted.google.com/search?q=Markup+(business)".into()
            )
        ]
    );
    // Underscores in the last two domain segments make the domain invalid.
    assert!(links("www.example_site.com").is_empty());
    assert!(links("www.a.b_c").is_empty());
    assert_eq!(links("www.a_b.example.com").len(), 1);
    // Inside a word, or without a period, there is no link.
    assert!(links("awww.example.com http://localhost").is_empty());
    assert_eq!(
        links("https://example.org/path_with_underscores?q=1&b=2."),
        [(
            "https://example.org/path_with_underscores?q=1&b=2",
            "https://example.org/path_with_underscores?q=1&b=2".into()
        )]
    );
}

/// GFM spec section 6.9, extended email autolinks.
#[test]
fn extended_email_autolinks_follow_the_gfm_examples() {
    assert_eq!(
        links("foo@bar.baz"),
        [("foo@bar.baz", "mailto:foo@bar.baz".into())]
    );
    assert_eq!(
        links("hello@mail+xyz.example isn't valid, but hello+xyz@mail.example is."),
        [(
            "hello+xyz@mail.example",
            "mailto:hello+xyz@mail.example".into()
        )]
    );
    assert_eq!(
        links("a.b-c_d@a.b"),
        [("a.b-c_d@a.b", "mailto:a.b-c_d@a.b".into())]
    );
    assert_eq!(
        links("a.b-c_d@a.b."),
        [("a.b-c_d@a.b", "mailto:a.b-c_d@a.b".into())]
    );
    assert!(links("a.b-c_d@a.b-").is_empty());
    assert!(links("a.b-c_d@a.b_").is_empty());
    assert_eq!(
        links("mailto:foo@bar.baz"),
        [("mailto:foo@bar.baz", "mailto:foo@bar.baz".into())]
    );
}

#[test]
fn inline_html_is_an_allowlist_of_styles_links_and_hidden_markup() {
    assert_eq!(html("<br>"), Html::Break);
    assert_eq!(html("<br/>"), Html::Break);
    assert_eq!(html("<b>"), Html::Style(Style::Strong, true));
    assert_eq!(html("</STRONG>"), Html::Style(Style::Strong, false));
    assert_eq!(html("<em>"), Html::Style(Style::Emphasis, true));
    assert_eq!(html("<del>"), Html::Style(Style::Strike, true));
    assert_eq!(html("<ins>"), Html::Style(Style::Underline, true));
    assert_eq!(html("<kbd>"), Html::Style(Style::Code, true));
    assert_eq!(html("<!-- a comment -->"), Html::Hidden);
    assert_eq!(html("<span style=\"color:red\">"), Html::Hidden);
    assert_eq!(html("</details>"), Html::Hidden);
    assert_eq!(
        html("<a href=\"https://example.org/?a=1&amp;b=2\" title='x'>"),
        Html::LinkOpen(Some("https://example.org/?a=1&b=2".into()))
    );
    assert_eq!(html("<a name=top>"), Html::LinkOpen(None));
    assert_eq!(html("</a>"), Html::LinkClose);
    assert_eq!(
        html("<img src=logo.png alt=\"The &quot;logo&quot;\" width=20>"),
        Html::Image {
            alt: "The \"logo\"".into(),
            target: Some("logo.png".into())
        }
    );
    // Scripts, frames, unknown tags and declarations stay literal, inert text.
    for raw in [
        "<script>",
        "</script>",
        "<iframe src=x>",
        "<x-y>",
        "<?php ?>",
        "<![CDATA[x]]>",
    ] {
        assert_eq!(html(raw), Html::Literal, "{raw}");
    }
}

#[test]
fn painting_a_link_keeps_the_covered_style_flags() {
    let span = |start, end, role, flags| Span {
        start,
        end,
        role,
        flags,
    };
    let mut spans = vec![span(0, 4, STYLE_PLAIN, 1), span(10, 12, STYLE_CODE, 0)];
    paint(&mut spans, 2..8, STYLE_LINK);
    assert_eq!(
        spans,
        [
            span(0, 2, STYLE_PLAIN, 1),
            span(2, 4, STYLE_LINK, 1),
            span(4, 8, STYLE_LINK, 0),
            span(10, 12, STYLE_CODE, 0),
        ]
    );
    let mut spans = Vec::new();
    paint(&mut spans, 1..3, STYLE_LINK);
    assert_eq!(spans, [span(1, 3, STYLE_LINK, 0)]);
}

//! Long-form text as HTML: articles and custom NIPs (markdown, NIP-23),
//! and wiki pages (AsciiDoc, NIP-54, read through the markdown renderer
//! after its headings and lists are turned into markdown's).
//!
//! The text is the author's, so nothing in it runs or reaches out: raw
//! HTML shows as text, links go only to http(s) addresses (opened without
//! a referrer) or, for `nostr:` ones, to Satori's own pages, and pictures
//! come through this server's `/img`, with the author for NIP-B7 healing.

use std::collections::HashMap;

use maud::{Markup, PreEscaped, html};
use nostr::prelude::*;
use pulldown_cmark::{CowStr, Event as Md, Options, Parser, Tag, TagEnd};
use satori_core::manager::Profile;

use crate::lightbox::{self, Item, Set};
use crate::render;

/// Markdown as safe HTML.
pub fn to_html(text: &str, author: &PublicKey, profiles: &HashMap<PublicKey, Profile>) -> Markup {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let mut out: Vec<Md> = Vec::new();
    // Inside a link or code, text stays text; elsewhere its bare links
    // and nostr: mentions become links.
    let mut in_link = 0usize;
    let mut in_code = 0usize;
    // A picture's alt text arrives as the text events between its start
    // and end; it's gathered and written with the <img>.
    let mut image: Option<(String, String)> = None;
    for ev in Parser::new_ext(text, options) {
        if let Some((_, alt)) = image.as_mut() {
            match ev {
                Md::Text(t) | Md::Code(t) => alt.push_str(&t),
                Md::End(TagEnd::Image) => {
                    let (src, alt) = image.take().unwrap_or_default();
                    out.push(Md::Html(CowStr::from(picture(
                        &src,
                        &alt,
                        author,
                        in_link > 0,
                    ))));
                }
                _ => {}
            }
            continue;
        }
        match ev {
            Md::Html(h) | Md::InlineHtml(h) => out.push(Md::Text(h)),
            Md::Start(Tag::Image { dest_url, .. }) => {
                image = Some((dest_url.to_string(), String::new()))
            }
            Md::Start(Tag::Link { dest_url, .. }) => {
                in_link += 1;
                out.push(Md::Html(CowStr::from(link_open(&dest_url))));
            }
            Md::End(TagEnd::Link) => {
                in_link = in_link.saturating_sub(1);
                out.push(Md::Html(CowStr::from("</a>")));
            }
            Md::Start(Tag::CodeBlock(k)) => {
                in_code += 1;
                out.push(Md::Start(Tag::CodeBlock(k)));
            }
            Md::End(TagEnd::CodeBlock) => {
                in_code = in_code.saturating_sub(1);
                out.push(Md::End(TagEnd::CodeBlock));
            }
            Md::Text(t) if in_link == 0 && in_code == 0 => {
                out.push(Md::Html(CowStr::from(
                    render::inline(&t, profiles).into_string(),
                )));
            }
            other => out.push(other),
        }
    }
    let mut html_out = String::new();
    pulldown_cmark::html::push_html(&mut html_out, out.into_iter());
    html! { div class="prose" { (PreEscaped(html_out)) } }
}

/// AsciiDoc (NIP-54 wiki pages), the part people write: `=` headings,
/// `*` and `.` lists, `*bold*` and `_italic_`, `[[links]]` left as words.
pub fn asciidoc_to_html(
    text: &str,
    author: &PublicKey,
    profiles: &HashMap<PublicKey, Profile>,
) -> Markup {
    let mut md = String::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        let level = trimmed.chars().take_while(|c| *c == '=').count();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            md.push_str(&"#".repeat(level));
            md.push_str(&trimmed[level..]);
        } else if let Some(item) = trimmed.strip_prefix(". ") {
            md.push_str("1. ");
            md.push_str(item);
        } else {
            md.push_str(&trimmed.replace("[[", "").replace("]]", ""));
        }
        md.push('\n');
    }
    to_html(&md, author, profiles)
}

fn escape(s: &str) -> String {
    html! { (s) }.into_string().replace('"', "&quot;")
}

/// An `<a>` for a link the author wrote: web links open elsewhere without
/// a referrer, nostr: ones open in Satori, anything else is no link.
fn link_open(dest: &str) -> String {
    let dest = dest.trim();
    if let Some(id) = dest.strip_prefix("nostr:") {
        let href = if id.starts_with("npub1") || id.starts_with("nprofile1") {
            Some(format!("/p/{id}"))
        } else if id.starts_with("note1") || id.starts_with("nevent1") {
            Some(format!("/e/{id}"))
        } else if id.starts_with("naddr1") {
            Some(format!("/a/{id}"))
        } else {
            None
        };
        if let Some(h) = href {
            return format!("<a href=\"{}\">", escape(&h));
        }
    }
    if dest.starts_with("https://") || dest.starts_with("http://") {
        return format!(
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer nofollow\">",
            escape(dest)
        );
    }
    // A relative or odd link: keep the words, lose the link.
    "<a>".to_string()
}

/// A picture, which opens in the lightbox unless its author made it a link.
fn picture(src: &str, alt: &str, author: &PublicKey, linked: bool) -> String {
    if !crate::media::loadable(src) {
        return escape(alt);
    }
    let img = html! {
        img src=(crate::media::picture_url(src, author)) alt=(alt) loading="lazy" decoding="async";
    };
    if linked {
        return img.into_string();
    }
    let item = Item::picture(src, alt);
    let label = alt.trim().is_empty().then_some("Open the picture");
    let set = Set::new(vec![item.clone()], author);
    lightbox::link(&set, &item, "prose-media", label, img).into_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(s: &str) -> String {
        to_html(s, &Keys::generate().public_key(), &HashMap::new()).into_string()
    }

    #[test]
    fn nothing_the_author_writes_runs() {
        let out = md(
            "hi <script>alert(1)</script> <img src=x onerror=y>\n\n<iframe src=\"https://evil\"></iframe>",
        );
        assert!(!out.contains("<script"), "{out}");
        assert!(!out.contains("<iframe"), "{out}");
        assert!(!out.contains("<img src=x"), "{out}");
        assert!(out.contains("&lt;script&gt;"), "{out}");
    }

    #[test]
    fn links_are_kept_to_the_web_and_satori() {
        let out = md(
            "[a](javascript:alert(1)) [b](https://ok.example/\"x) [c](nostr:npub1abc) [d](/local)",
        );
        assert!(!out.contains("javascript:"), "{out}");
        assert!(out.contains("href=\"https://ok.example/&quot;x\""), "{out}");
        assert!(
            out.contains("rel=\"noopener noreferrer nofollow\""),
            "{out}"
        );
        assert!(out.contains("href=\"/p/npub1abc\""), "{out}");
        assert!(out.contains("<a>d</a>"), "{out}");
    }

    #[test]
    fn pictures_come_through_this_server() {
        let out = md("![a cat](https://cdn.example/cat.png) ![no](http://127.0.0.1/x.png)");
        assert!(
            out.contains("src=\"/img?u=https%3A%2F%2Fcdn.example%2Fcat.png"),
            "{out}"
        );
        assert!(out.contains("alt=\"a cat\""), "{out}");
        let hash = "ab".repeat(32);
        let blossom = md(&format!("![tea](blossom:{hash}.jpg) ![no](blossom:12)"));
        assert_eq!(blossom.matches("<img").count(), 1, "{blossom}");
        // It opens larger, unless it's a link already.
        assert!(out.contains("h-target=\"#lightbox\""), "{out}");
        let linked = md("[![a](https://a.example/a.png)](https://a.example/)");
        assert!(
            linked.contains("<img") && !linked.contains("lightbox"),
            "{linked}"
        );
        assert!(
            !out.contains("127.0.0.1"),
            "an internal address isn't fetched: {out}"
        );
    }

    #[test]
    fn words_keep_their_spaces_and_bare_links() {
        let out = md("read **this** and https://example.com/page now");
        assert!(out.contains("read <strong>this</strong> and "), "{out}");
        assert!(out.contains("href=\"https://example.com/page\""), "{out}");
    }

    #[test]
    fn asciidoc_headings_and_lists() {
        let out = asciidoc_to_html(
            "= Title\n\n== Part\n\n. one\n. two\n\nsee [[Other page]]",
            &Keys::generate().public_key(),
            &HashMap::new(),
        )
        .into_string();
        assert!(out.contains("<h1>Title</h1>"), "{out}");
        assert!(out.contains("<h2>Part</h2>"), "{out}");
        assert!(out.contains("<ol>"), "{out}");
        assert!(out.contains("see Other page"), "{out}");
    }
}

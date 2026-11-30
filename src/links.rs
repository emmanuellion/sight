//! Aperçus de liens : le premier lien d'un message, et ce qu'une page dit d'elle-même (titre,
//! description, site, image), lu par l'appli de l'auteur seulement. Sans dépendance : les balises
//! `<meta>` d'Open Graph et `<title>` suffisent.

/// The first http(s) link in `text`, without the punctuation that usually follows one.
pub fn first_link(text: &str) -> Option<&str> {
    let start = ["https://", "http://"].iter().filter_map(|p| text.find(p)).min()?;
    let rest = &text[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let link = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'', '»']);
    (link.len() > "https://".len()).then_some(link)
}

/// What a page says of itself.
#[derive(Debug, PartialEq, Default)]
pub struct Page {
    pub title: String,
    pub description: String,
    pub site: String,
    /// Its image's address, made absolute.
    pub image: Option<String>,
}

/// Reads `html` (the start of the page at `url` is enough: these tags are in its head). None
/// without a title.
pub fn read_page(html: &str, url: &str) -> Option<Page> {
    let mut page = Page::default();
    let mut og_title = None;
    for tag in html.split('<').skip(1) {
        let Some(tag) = tag.split('>').next() else { continue };
        if !tag.get(..5).is_some_and(|t| t.eq_ignore_ascii_case("meta ")) {
            continue;
        }
        let key = attr(tag, "property").or_else(|| attr(tag, "name")).map(|k| k.to_lowercase());
        let Some(content) = attr(tag, "content") else { continue };
        let content = decode(&content);
        if content.is_empty() {
            continue; // an empty title must not hide the page's <title>
        }
        match key.as_deref() {
            Some("og:title" | "twitter:title") if og_title.is_none() => og_title = Some(content),
            Some("og:description" | "twitter:description" | "description") if page.description.is_empty() => {
                page.description = content
            }
            Some("og:site_name") => page.site = content,
            Some("og:image" | "og:image:url" | "twitter:image") if page.image.is_none() => {
                page.image = absolute(&content, url)
            }
            _ => {}
        }
    }
    page.title = match og_title {
        Some(t) => t,
        None => {
            let lower = html.to_ascii_lowercase(); // same byte offsets as `html`
            let start = lower.find("<title")?;
            let open = start + lower[start..].find('>')? + 1;
            let close = open + lower[open..].find("</title")?;
            decode(&html[open..close])
        }
    };
    page.title = page.title.split_whitespace().collect::<Vec<_>>().join(" ");
    if page.site.is_empty() {
        page.site = host(url).trim_start_matches("www.").to_string();
    }
    (!page.title.is_empty()).then_some(page)
}

/// The value of attribute `name` in a tag's text, quoted with " or '.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase(); // same byte offsets as `tag`
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        // A whole attribute name: "content", not "data-content".
        if at > 0 && !lower.as_bytes()[at - 1].is_ascii_whitespace() {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value = &rest[1..];
        return Some(value[..value.find(quote)?].to_string());
    }
    None
}

/// The usual HTML entities back to their characters.
fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // In bytes: `;` is ASCII, so `end` falls between characters even after an "é".
        let Some(end) = rest.bytes().take(10).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let c = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            e => match e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                Some(hex) => u32::from_str_radix(hex, 16).ok().and_then(char::from_u32),
                None => e.strip_prefix('#').and_then(|d| d.parse().ok()).and_then(char::from_u32),
            },
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// "https://site.fr/a/b" → "site.fr".
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// `link` as an absolute http(s) address, relative to the page at `url`.
fn absolute(link: &str, url: &str) -> Option<String> {
    let scheme = url.split_once("://")?.0;
    let link = link.trim();
    match () {
        _ if link.starts_with("https://") || link.starts_with("http://") => Some(link.to_string()),
        _ if link.starts_with("//") => Some(format!("{scheme}:{link}")),
        _ if link.starts_with('/') => Some(format!("{scheme}://{}{link}", host(url))),
        _ => None,
    }
}

#[test]
fn links_are_found_in_messages() {
    assert_eq!(first_link("regarde https://exemple.fr/a?b=1, c'est fou"), Some("https://exemple.fr/a?b=1"));
    assert_eq!(first_link("(http://x.io/page)."), Some("http://x.io/page"));
    assert_eq!(first_link("pas de lien ici"), None);
    assert_eq!(first_link("https://"), None);
}

#[test]
fn pages_say_what_they_are() {
    let html = r#"<html><head><title>Ignored</title>
        <meta name="twitter:title" content="">
        <meta property="og:title" content="Le jeu &amp; ses secrets">
        <meta name="description" content='Une &quot;description&quot; &#233;crite'>
        <meta property="og:image" content="/img/cover.png"><meta data-content="x" content="y" name="other">
        </head>"#;
    let page = read_page(html, "https://www.exemple.fr/article/1").unwrap();
    assert_eq!(page.title, "Le jeu & ses secrets");
    assert_eq!(page.description, "Une \"description\" écrite");
    assert_eq!(page.site, "exemple.fr");
    assert_eq!(page.image.as_deref(), Some("https://www.exemple.fr/img/cover.png"));
    let plain = read_page("<TITLE>\n  Titre  seul </TITLE>", "http://a.b/").unwrap();
    assert_eq!((plain.title.as_str(), plain.image), ("Titre seul", None));
    assert_eq!(read_page("<p>rien</p>", "http://a.b/"), None);
}

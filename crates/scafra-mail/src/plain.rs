//! Makes the text of a mail from its HTML, for readers without HTML.

/// Keeps the words, the paragraphs and the addresses of links. It is for the
/// HTML of mail templates, and does not try to be a browser.
pub(crate) fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len() / 2);
    let mut rest = html;
    let mut link: Option<(String, usize)> = None;
    while let Some(start) = rest.find('<') {
        push_words(&mut text, &rest[..start]);
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let Some(end) = rest.find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let name = tag
            .split(|character: char| character.is_whitespace() || character == '/')
            .find(|part| !part.is_empty())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let closes = tag.starts_with('/');
        match name.as_str() {
            // Nothing in them is for people.
            "style" | "script" | "title" if !closes => {
                let end = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = lower.find(&end).map_or("", |place| &rest[place..]);
            }
            "a" if !closes => link = address(tag).map(|address| (address, text.len())),
            "a" => {
                if let Some((address, start)) = link.take() {
                    if text.get(start..).map(str::trim) != Some(address.as_str()) {
                        text.push_str(&format!(": {address} "));
                    }
                }
            }
            "br" => text.push('\n'),
            "li" if !closes => text.push_str("\n- "),
            "p" | "div" | "h1" | "h2" | "h3" | "table" | "ul" | "ol" => text.push_str("\n\n"),
            "tr" => text.push('\n'),
            "td" | "th" if closes => text.push(' '),
            _ => {}
        }
    }
    push_words(&mut text, rest);
    tidy(&text)
}

fn address(tag: &str) -> Option<String> {
    let place = tag.to_ascii_lowercase().find("href=")? + 5;
    let value = tag.get(place..)?;
    let quote = value.chars().next()?;
    let address = if matches!(quote, '"' | '\'') {
        value[1..].split(quote).next()?
    } else {
        value.split_whitespace().next()?
    };
    let mut decoded = String::new();
    push_decoded(&mut decoded, address);
    decoded.contains(':').then_some(decoded)
}

/// Line breaks in the file mean nothing.
fn push_words(text: &mut String, words: &str) {
    if words.starts_with(char::is_whitespace) && !text.ends_with(char::is_whitespace) {
        text.push(' ');
    }
    let mut first = true;
    for word in words.split_whitespace() {
        if !first {
            text.push(' ');
        }
        first = false;
        push_decoded(text, word);
    }
    if !first && words.ends_with(char::is_whitespace) {
        text.push(' ');
    }
}

fn push_decoded(text: &mut String, mut rest: &str) {
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let known = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let character = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                name => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((character, end))
        });
        match known {
            Some((character, end)) => {
                text.push(character);
                rest = &rest[end + 1..];
            }
            None => {
                text.push('&');
                rest = &rest[1..];
            }
        }
    }
    text.push_str(rest);
}

/// At most one empty line in a row.
fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut empty = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if !tidy.is_empty() {
            tidy.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        tidy.push_str(line);
    }
    tidy.push('\n');
    tidy
}

#[cfg(test)]
mod tests {
    use super::plain_text;

    #[test]
    fn the_words_and_links_of_a_page_are_kept() {
        let html = "<!doctype html><html><head><title>x</title><style>p { a: b }</style></head>
            <body><h1>Hello &amp; welcome, J&#248;rn</h1>
            <p>Confirm   your
               address:<br><a href=\"https://shop.example/c?a=1&amp;b=2\">Confirm</a></p>
            <!-- not this --><ul><li>One</li><li>Two</li></ul>
            <p>Or open <a href='https://shop.example'>https://shop.example</a></p></body></html>";
        assert_eq!(
            plain_text(html),
            "Hello & welcome, J\u{f8}rn\n\nConfirm your address:\nConfirm: https://shop.example/c?a=1&b=2\n\n- One\n- Two\n\nOr open https://shop.example\n"
        );
    }

    #[test]
    fn broken_html_is_no_problem() {
        for html in [
            "<",
            "<a href=",
            "&",
            "&#xffffffff;",
            "<style>",
            "a < b",
            "<!--",
            "<a href='",
        ] {
            let _ = plain_text(html);
        }
        assert_eq!(plain_text("R&D"), "R&D\n");
    }
}

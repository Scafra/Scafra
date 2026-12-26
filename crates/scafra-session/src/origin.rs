//! Whether a request comes from a page of the application.
//!
//! Every browser since 2023 says where a request comes from in
//! `Sec-Fetch-Site`, and older ones send `Origin` with a form. A page cannot
//! change either of them, so no token has to be put into the forms.

use axum::http::{header, HeaderMap, HeaderName, Uri};

/// Where a request comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A page of the application, or the address field of the browser.
    Own,
    /// Another site.
    Foreign,
    /// The request does not say, so it is not from a browser of today.
    Unknown,
}

/// `trusted` has origins such as `https://admin.example.com`.
pub fn source(headers: &HeaderMap, uri: &Uri, trusted: &[String]) -> Source {
    const FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
    // Two of the same header is an attempt to confuse someone.
    let single = |name: HeaderName| {
        let mut values = headers.get_all(name).iter();
        match (values.next(), values.next()) {
            (None, _) => Ok(None),
            (Some(value), None) => value.to_str().map(Some).map_err(|_| ()),
            (Some(_), Some(_)) => Err(()),
        }
    };
    let (Ok(site), Ok(origin)) = (single(FETCH_SITE), single(header::ORIGIN)) else {
        return Source::Foreign;
    };
    let is_trusted = origin.is_some_and(|origin| {
        trusted
            .iter()
            .any(|trusted| trusted.eq_ignore_ascii_case(origin))
    });
    match (site, origin) {
        _ if is_trusted => Source::Own,
        (Some("same-origin" | "none"), _) => Source::Own,
        (Some(_), _) => Source::Foreign,
        (None, None) => Source::Unknown,
        (None, Some(origin)) => {
            let host = headers
                .get(header::HOST)
                .and_then(|host| host.to_str().ok())
                .or_else(|| uri.authority().map(|authority| authority.as_str()));
            let from = origin.split_once("://").map(|(_, host)| host);
            match from.zip(host) {
                Some((from, host)) if from.eq_ignore_ascii_case(host) => Source::Own,
                _ => Source::Foreign,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_and_trusted_pages_are_own() {
        let from = |headers: &[(&'static str, &'static str)]| {
            let mut map = HeaderMap::new();
            map.insert("host", "shop.example".parse().expect("a value"));
            for (name, value) in headers {
                map.append(*name, value.parse().expect("a value"));
            }
            let trusted = ["https://admin.example".to_owned()];
            source(&map, &Uri::from_static("/orders"), &trusted)
        };
        assert_eq!(from(&[("sec-fetch-site", "same-origin")]), Source::Own);
        assert_eq!(from(&[("sec-fetch-site", "none")]), Source::Own);
        assert_eq!(from(&[("origin", "https://shop.example")]), Source::Own);
        assert_eq!(
            from(&[
                ("sec-fetch-site", "cross-site"),
                ("origin", "https://admin.example")
            ]),
            Source::Own
        );
        for foreign in [
            &[("sec-fetch-site", "cross-site")][..],
            &[("sec-fetch-site", "same-site")],
            &[("origin", "https://evil.example")],
            &[("origin", "https://shop.example.evil.example")],
            &[("origin", "null")],
            &[
                ("sec-fetch-site", "same-origin"),
                ("sec-fetch-site", "cross-site"),
            ],
            // The browser knows best.
            &[
                ("sec-fetch-site", "cross-site"),
                ("origin", "https://shop.example"),
            ],
        ] {
            assert_eq!(from(foreign), Source::Foreign, "{foreign:?}");
        }
        assert_eq!(from(&[]), Source::Unknown);
    }
}

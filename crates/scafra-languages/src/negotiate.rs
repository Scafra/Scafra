//! What a reader understands, from `Accept-Language`.

/// The place in `known` of the language that the reader likes most, or `None`.
///
/// `da-DK` finds `da`, and `pt` finds `pt-BR`. A list that is not valid is read
/// as far as it can be.
pub(crate) fn choose(accept: &str, known: &[&str]) -> Option<usize> {
    let mut wanted = accept
        .split(',')
        .take(20)
        .filter_map(|part| {
            let mut parts = part.split(';').map(str::trim);
            let name = parts.next().filter(|name| !name.is_empty())?;
            let quality = parts
                .find_map(|part| part.strip_prefix("q="))
                .map_or(1.0, |quality| quality.trim().parse::<f32>().unwrap_or(0.0));
            (quality > 0.0).then_some((name, quality))
        })
        .collect::<Vec<_>>();
    // Those that are liked as much stay in their order.
    wanted.sort_by(|one, other| other.1.total_cmp(&one.1));
    wanted.into_iter().find_map(|(name, _)| find(name, known))
}

/// The place of one language.
pub(crate) fn find(name: &str, known: &[&str]) -> Option<usize> {
    let main = |name: &str| name.split(['-', '_']).next().map(str::to_ascii_lowercase);
    let exact = known
        .iter()
        .position(|known| known.eq_ignore_ascii_case(name));
    exact
        .or_else(|| {
            // `da-DK` is Danish, and an application with `pt` and `pt-BR` has
            // the general one for `pt-PT`.
            let wanted = main(name)?;
            known
                .iter()
                .position(|known| known.eq_ignore_ascii_case(&wanted))
        })
        .or_else(|| {
            let wanted = main(name)?;
            known
                .iter()
                .position(|known| main(known).as_ref() == Some(&wanted))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_that_is_liked_most_and_known_is_chosen() {
        let known = ["en", "da", "pt-BR", "de-AT", "de"];
        for (accept, language) in [
            ("da", Some("da")),
            ("da-DK,da;q=0.9,en;q=0.8", Some("da")),
            ("fr-FR, fr;q=0.9, en;q=0.5, da;q=0.7", Some("da")),
            ("pt-PT", Some("pt-BR")),
            ("de-CH", Some("de")),
            ("DE-at", Some("de-AT")),
            ("fr", None),
            ("*", None),
            ("", None),
            ("da;q=0", None),
            ("da;q=nonsense, en", Some("en")),
            (";;;,,;q=1", None),
        ] {
            assert_eq!(
                choose(accept, &known).map(|at| known[at]),
                language,
                "{accept}"
            );
        }
    }
}

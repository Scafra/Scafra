//! Named parameters in SQL written by the application.

/// `name = :name` becomes `name = $1`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Statement {
    pub(crate) sql: String,
    /// The same with `?`, for MySQL.
    pub(crate) positional: String,
    /// The argument for `$1`, `$2` and so on.
    pub(crate) parameters: Vec<String>,
    /// The argument for each `?`.
    pub(crate) occurrences: Vec<String>,
    /// The words outside text and comments, in lowercase.
    words: Vec<String>,
}

impl Statement {
    pub(crate) fn contains(&self, word: &str) -> bool {
        self.words.iter().any(|candidate| candidate == word)
    }

    pub(crate) fn parse(source: &str) -> Result<Self, String> {
        let text = source.trim().trim_end_matches(';').trim_end();
        let characters = text.chars().collect::<Vec<_>>();
        let at = |index: usize| characters.get(index).copied();
        let mut sql = String::new();
        let mut positional = String::new();
        let mut occurrences = Vec::new();
        let mut parameters = Vec::<String>::new();
        let mut words = Vec::new();
        let mut index = 0;
        while let Some(character) = at(index) {
            let end = match character {
                '\'' => {
                    let escapes = index > 0
                        && matches!(at(index - 1), Some('e' | 'E'))
                        && (index < 2 || !is_word(at(index - 2)));
                    end_of_quote(&characters, index, '\'', escapes)?
                }
                '"' => end_of_quote(&characters, index, '"', false)?,
                '-' if at(index + 1) == Some('-') => characters[index..]
                    .iter()
                    .position(|character| *character == '\n')
                    .map_or(characters.len(), |length| index + length),
                '/' if at(index + 1) == Some('*') => end_of_comment(&characters, index)?,
                '$' if at(index + 1).is_some_and(|next| next.is_ascii_digit()) => {
                    return Err(
                        "write parameters by name, for example `:status` instead of `$1`"
                            .to_owned(),
                    )
                }
                '$' if !(index > 0 && is_word(at(index - 1))) => {
                    end_of_dollar_quote(&characters, index)?
                }
                ':' if at(index + 1) == Some(':') => index + 2,
                ':' if at(index + 1)
                    .is_some_and(|next| next.is_ascii_alphabetic() || next == '_') =>
                {
                    let end = end_of_word(&characters, index + 1);
                    let name = characters[index + 1..end].iter().collect::<String>();
                    occurrences.push(name.clone());
                    positional.push('?');
                    let position = parameters
                        .iter()
                        .position(|parameter| *parameter == name)
                        .unwrap_or_else(|| {
                            parameters.push(name);
                            parameters.len() - 1
                        });
                    sql.push_str(&format!("${}", position + 1));
                    index = end;
                    continue;
                }
                character if character.is_alphabetic() || character == '_' => {
                    let end = end_of_word(&characters, index);
                    words.push(
                        characters[index..end]
                            .iter()
                            .collect::<String>()
                            .to_lowercase(),
                    );
                    end
                }
                ';' => return Err("a query can only hold one statement".to_owned()),
                _ => index + 1,
            };
            sql.extend(&characters[index..end]);
            positional.extend(&characters[index..end]);
            index = end;
        }
        if words.is_empty() {
            return Err("the query is empty".to_owned());
        }
        Ok(Self {
            sql,
            positional,
            parameters,
            occurrences,
            words,
        })
    }
}

fn is_word(character: Option<char>) -> bool {
    character.is_some_and(|character| character.is_alphanumeric() || character == '_')
}

fn end_of_word(characters: &[char], start: usize) -> usize {
    (start..characters.len())
        .find(|index| !is_word(Some(characters[*index])))
        .unwrap_or(characters.len())
}

fn end_of_quote(
    characters: &[char],
    start: usize,
    quote: char,
    escapes: bool,
) -> Result<usize, String> {
    let mut index = start + 1;
    while index < characters.len() {
        if escapes && characters[index] == '\\' {
            index += 2;
        } else if characters[index] == quote {
            if characters.get(index + 1) == Some(&quote) {
                index += 2;
            } else {
                return Ok(index + 1);
            }
        } else {
            index += 1;
        }
    }
    Err(format!("the query has a {quote} that is never closed"))
}

fn end_of_comment(characters: &[char], start: usize) -> Result<usize, String> {
    let mut depth = 0_u32;
    let mut index = start;
    while index + 1 < characters.len() {
        match (characters[index], characters[index + 1]) {
            ('/', '*') => {
                depth += 1;
                index += 2;
            }
            ('*', '/') => {
                depth -= 1;
                index += 2;
                if depth == 0 {
                    return Ok(index);
                }
            }
            _ => index += 1,
        }
    }
    Err("the query has a comment that is never closed".to_owned())
}

fn end_of_dollar_quote(characters: &[char], start: usize) -> Result<usize, String> {
    let tag_end = end_of_word(characters, start + 1);
    if characters.get(tag_end) != Some(&'$') {
        return Ok(start + 1);
    }
    let tag = &characters[start..=tag_end];
    (tag_end + 1..characters.len())
        .find(|index| characters[*index..].starts_with(tag))
        .map(|index| index + tag.len())
        .ok_or_else(|| "the query has a $ quote that is never closed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(source: &str) -> (String, Vec<String>) {
        let statement = Statement::parse(source).unwrap();
        (statement.sql, statement.parameters)
    }

    #[test]
    fn names_become_positions_and_are_reused() {
        assert_eq!(
            sql("select * from t where a = :a and (b > :min or a <> :a);"),
            (
                "select * from t where a = $1 and (b > $2 or a <> $1)".to_owned(),
                vec!["a".to_owned(), "min".to_owned()]
            )
        );
    }

    #[test]
    fn a_question_mark_is_written_for_each_use() {
        let statement = Statement::parse("select :a, :b, :a").unwrap();
        assert_eq!(statement.positional, "select ?, ?, ?");
        assert_eq!(statement.occurrences, ["a", "b", "a"]);
    }

    #[test]
    fn text_comments_and_casts_are_left_alone() {
        for source in [
            "select ':a', 'it''s :b', e'\\' :c', \":d\", x::text",
            "select 1 -- :a\n + 2 /* :b /* :c */ :d */",
            "select $$ :a $$, $tag$ :b $$ :c $tag$, items[1:2]",
        ] {
            assert_eq!(sql(source), (source.to_owned(), Vec::new()));
        }
    }

    #[test]
    fn mistakes_have_readable_messages() {
        for (source, message) in [
            ("select $1", "by name"),
            ("select 'a", "never closed"),
            ("select 1; delete from t", "one statement"),
            ("  ", "empty"),
        ] {
            assert!(Statement::parse(source).unwrap_err().contains(message));
        }
    }

    #[test]
    fn words_in_text_do_not_count() {
        let statement = Statement::parse("select 'order' from t").unwrap();
        assert!(!statement.contains("order") && statement.contains("select"));
    }
}

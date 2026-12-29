use std::ops::Range;
use std::sync::LazyLock;

use nosco_models::Person;
use regex::Regex;

use super::{ABSTRACT, FIRST_SECTION, REF_HEADING};

pub(super) struct Byline<'a> {
    pub range: Range<usize>,
    pub rows: Vec<(Person, &'a str)>,
}

// The gap before an italic affiliation can split a printed row into two
// layout lines. Require consecutive rows so a title above a university
// isn't enough to identify an author.
pub(super) fn find(text: &str) -> Option<Byline<'_>> {
    static ROW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?m)^((?:(?:\p{Lu}[\p{Lu}’'-]+|(?:\p{Lu}\.)+) ){1,4}\p{Lu}[\p{Lu}’'-]+)",
            r"[ \n](\p{Lu}\p{Ll}[^\n]*(?:\n[^\n]+@[^\n]+|\n\p{Lu}\p{Ll}[^\n]*){0,2})$",
        ))
        .unwrap()
    });
    static INSTITUTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:University|Universität|Université|Ecole|École|College|Institute|School|Academy|Centre|Center|Laboratory|Department|Faculty|Hospital)\b").unwrap()
    });
    static GROUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:GROUP|TEAM|CONSORTIUM|COLLABORATION|COMMITTEE|UNIVERSITY|INSTITUTE|DEPARTMENT|RESEARCH NOTE|EDITED BY|REVIEWED BY|HANDLING EDITOR|ACADEMIC EDITOR)\b").unwrap()
    });

    let end: usize = text
        .split_inclusive('\n')
        .take(32)
        .take_while(|line| {
            !ABSTRACT.is_match(line)
                && !FIRST_SECTION.is_match(line.trim())
                && !REF_HEADING.is_match(line.trim())
        })
        .map(str::len)
        .sum();
    let mut byline = Byline {
        range: 0..0,
        rows: Vec::new(),
    };
    for caps in ROW.captures_iter(&text[..end]) {
        let range = caps.get(0).unwrap().range();
        let (_, [name, affiliation]) = caps.extract();
        if !INSTITUTION.is_match(affiliation) || GROUP.is_match(name) {
            continue;
        }
        if range.start != byline.range.end + 1 {
            if byline.rows.len() >= 2 {
                break;
            }
            byline.rows.clear();
        }
        if byline.rows.is_empty() {
            byline.range.start = range.start;
        }
        byline.range.end = range.end;
        byline.rows.push((person(name), affiliation));
    }
    (byline.rows.len() >= 2).then_some(byline)
}

fn person(name: &str) -> Person {
    let mut parts = name.split_whitespace();
    let first_name = parts.next().map(name_case);
    let last_name = parts.next_back().map(name_case);
    let middle = parts.map(name_case).collect::<Vec<_>>().join(" ");
    Person {
        first_name,
        middle_name: (!middle.is_empty()).then_some(middle),
        last_name,
        raw_name: Some(name.to_owned()),
        ..Default::default()
    }
}

fn name_case(word: &str) -> String {
    let mut result = String::new();
    for part in word.split_inclusive(['-', '\'', '’', '.']) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            result.push(first);
            result.push_str(&chars.as_str().to_lowercase());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_initials_and_capitalizes_each_part_of_a_name() {
        let byline = find(
            "ÉVA-MARIE O’NEILL Dublin City University\nJ. C.W. GARCÍA-LÓPEZ University of Madrid",
        )
        .unwrap();
        assert_eq!(byline.rows[0].0.full_name(), "Éva-Marie O’Neill");
        assert_eq!(byline.rows[1].0.full_name(), "J. C.W. García-López");
    }

    #[test]
    fn sidebar_labels_are_not_contributors() {
        assert!(find("EDITED BY\nJane Smith\nDublin City University\nREVIEWED BY\nAlex Lee\nUniversity of Madrid").is_none());
    }

    #[test]
    fn ignores_headings_groups_and_body_text() {
        assert!(
            find("RESEARCH NOTE\nStanford University\nSTUDY GROUP Harvard University").is_none()
        );
        assert!(
            find(concat!(
                "ELECTION FINANCE\nStanford University\nAbstract. Results\n",
                "MARIA SILFA Ohio State University\nANDREW HALL Stanford University"
            ))
            .is_none()
        );
        assert!(
            find("Maria Silfa Ohio State University\nAndrew Hall Stanford University").is_none()
        );
    }
}

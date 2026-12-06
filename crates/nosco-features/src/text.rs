use std::sync::LazyLock;

use nosco_lexicon::Lexicon;
use nosco_pdf::LayoutToken;
use regex::Regex;

use crate::factory::*;
use crate::{
    FeatureMatrix, FeatureTable, LINE, boundary, clean_token, flag, token_classes, whitespace_free,
};

static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i-u)(?:(?:https?|ftp)\s{0,2}:\s{0,2}//|www\s{0,2}\.)\s{0,2}",
        r"[-A-Z0-9+&@#/%?=~_()|!:.;]*[-A-Z0-9+&@#/%=~_()]",
    ))
    .expect("valid GROBID URL pattern")
});
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\w+(?:[.\-_,]\w+)?\s?(?:[.\-_,]\w+)?\s?@\s?\w+(?:\s?[.\-]\s?\w+)+)")
        .expect("valid GROBID email pattern")
});
static DOI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"10\.[0-9]{4,5}/[^\x09-\x0d ]+[^;,.\x09-\x0d ]").expect("valid GROBID DOI pattern")
});
static ARXIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u:arXiv\s?(?:\.org)?\s?:\s?",
        r"(?:[0-9]{4}\s?\.\s?[0-9]{4,5}|[ a-zA-Z.\-]*\s?/\s?[0-9]{7})(?:v[0-9]+)?)",
    ))
    .expect("valid GROBID arXiv pattern")
});

pub(crate) fn match_flags(len: usize, ranges: Vec<(usize, usize)>) -> Vec<bool> {
    let mut result = vec![false; len];
    for (start, end) in ranges {
        result[start..=end].fill(true);
    }
    result
}

/// Project character matches onto token offsets using GROBID's start/end rules.
pub(crate) fn address_flags(tokens: &[&str], email: bool) -> Vec<bool> {
    let pattern = if email { &EMAIL } else { &URL };
    pattern_flags(tokens, &[pattern])
}

fn pattern_flags(tokens: &[&str], patterns: &[&LazyLock<Regex>]) -> Vec<bool> {
    let mut text = String::new();
    let mut starts = Vec::with_capacity(tokens.len());
    for token in tokens {
        starts.push(text.len());
        text.push_str(token);
    }
    let mut flags = vec![false; tokens.len()];
    mark_pattern_hits(&text, &starts, patterns, &mut flags);
    flags
}

fn mark_pattern_hits(
    text: &str,
    starts: &[usize],
    patterns: &[&LazyLock<Regex>],
    flags: &mut [bool],
) {
    for pattern in patterns {
        let mut cursor = 0;
        for hit in pattern.find_iter(text) {
            let start = cursor + starts[cursor..].partition_point(|&offset| offset < hit.start());
            if start == starts.len() {
                break;
            }
            let end = (start + starts[start..].partition_point(|&offset| offset < hit.end()))
                .saturating_sub(1)
                .max(start);
            flags[start..=end].fill(true);
            cursor = end + 1;
        }
    }
}

/// Takes pre-tokenized date input, with one row per non-whitespace token.
pub fn extract_date_table(tokens: &[&str], _lexicon: &Lexicon) -> FeatureTable {
    let tokens: Vec<_> = tokens
        .iter()
        .filter_map(|text| whitespace_free(text))
        .filter(|text| {
            !text.starts_with("@IMAGE")
                && ![".pbm", ".svg", ".jpg", ".png"]
                    .iter()
                    .any(|p| text.contains(p))
        })
        .collect();
    let mut table = FeatureTable::with_capacity(tokens.len(), 18);
    for (i, text) in tokens.iter().enumerate() {
        table.push_lexical(text);
        table.push_static(boundary(i == 0, i + 1 == tokens.len(), LINE));
        table.push_statics(token_classes(text, false));
        table.push_statics([
            flag(is_year(text)),
            flag(is_month(text)),
            punct_type(text),
            "<date>",
        ]);
    }
    table
}

pub fn extract_date_features(tokens: &[&str], lexicon: &Lexicon) -> FeatureMatrix {
    extract_date_table(tokens, lexicon).into_matrix()
}

pub fn extract_name_citation_table(tokens: &[&str], lexicon: &Lexicon) -> FeatureTable {
    extract_names_table(tokens, lexicon)
}

pub fn extract_name_citation_features(tokens: &[&str], lexicon: &Lexicon) -> FeatureMatrix {
    extract_names_table(tokens, lexicon).into_matrix()
}

pub fn extract_name_citation_features_layout(
    tokens: &[LayoutToken],
    lexicon: &Lexicon,
) -> FeatureMatrix {
    extract_names_table(&layout_parts(tokens), lexicon).into_matrix()
}

/// The header author parser removes internal line breaks before generating name rows.
pub fn extract_name_header_table(
    tokens: &[&str],
    _line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureTable {
    let end = tokens.iter().rposition(|token| !token.trim().is_empty());
    let Some(end) = end else {
        return FeatureTable::default();
    };
    let tokens: Vec<_> = tokens[..=end]
        .iter()
        .map(|&token| if is_line_break(token) { " " } else { token })
        .collect();
    extract_names_table(&tokens, lexicon)
}

pub fn extract_name_header_features(
    tokens: &[&str],
    line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureMatrix {
    extract_name_header_table(tokens, line_starts, lexicon).into_matrix()
}

fn is_line_break(text: &str) -> bool {
    matches!(text, "\n" | "\r" | "\r\n")
}

fn extract_names_table(tokens: &[&str], lexicon: &Lexicon) -> FeatureTable {
    let title = match_flags(tokens.len(), lexicon.in_person_title_positions(tokens));
    let suffix = match_flags(tokens.len(), lexicon.in_person_suffix_positions(tokens));
    let mut table = FeatureTable::with_capacity(tokens.len(), 21);
    for (i, text) in tokens.iter().enumerate() {
        let Some(text) = clean_token(text) else {
            continue;
        };
        let end = i + 1 == tokens.len()
            || tokens[i + 1..]
                .iter()
                .find(|&&t| t != " ")
                .is_some_and(|t| is_line_break(t));
        table.push_lexical(&text);
        // FeaturesVectorName resets the newline flag at every non-space token.
        table.push_static(boundary(i == 0, end, LINE));
        table.push_statics(token_classes(&text, false));
        table.push_statics([
            flag(lexicon.in_dictionary(&text)),
            flag(lexicon.in_first_names(&text)),
            flag(lexicon.in_last_names(&text)),
            flag(title[i]),
            flag(suffix[i]),
            punct_type(&text),
            "0",
        ]);
    }
    table
}

/// Takes one affiliation sequence. Supply line starts and/or explicit newline tokens.
pub fn extract_affiliation_table(
    tokens: &[&str],
    line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureTable {
    let mut next_starts_line = true;
    let mut visible = Vec::with_capacity(tokens.len());
    for (i, &token) in tokens.iter().enumerate() {
        next_starts_line |= line_starts.get(i).copied().unwrap_or(false) || is_line_break(token);
        if token.contains("@newline") {
            next_starts_line = true;
            continue;
        }
        if let Some(text) = whitespace_free(token) {
            visible.push((text, next_starts_line));
            next_starts_line = false;
        }
    }
    let terms: Vec<_> = visible.iter().map(|(text, _)| text.as_ref()).collect();
    let location = match_flags(terms.len(), lexicon.in_location_positions(&terms));
    let countries = country_flags(&terms, lexicon);
    let mut table = FeatureTable::with_capacity(visible.len(), 22);
    for (i, (text, start)) in visible.iter().enumerate() {
        let end = visible.get(i + 1).is_none_or(|(_, start)| *start);
        table.push_lexical(text);
        table.push_static(boundary(*start, end, LINE));
        table.push_statics(token_classes(text, true));
        table.push_statics([
            flag(is_proper_name(text, lexicon)),
            flag(lexicon.in_dictionary(text)),
            "0", // The Java affiliation builder never sets firstName.
            flag(location[i]),
            flag(countries[i]),
            punct_type(text),
        ]);
        let shape = word_shape(text);
        table.push_str(&shape);
        table.push_static("<affiliation>");
    }
    table
}

pub fn extract_affiliation_features(
    tokens: &[&str],
    line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureMatrix {
    extract_affiliation_table(tokens, line_starts, lexicon).into_matrix()
}

fn country_flags(terms: &[&str], lexicon: &Lexicon) -> Vec<bool> {
    // The 0.9.1 CountryCodes.xml entries are at most 16 analyzer tokens
    // (excluding whitespace). The existing country map exposes whole names.
    const MAX_COUNTRY_TERMS: usize = 16;
    let mut flags = vec![false; terms.len()];
    let mut phrase = String::new();
    for start in 0..terms.len() {
        phrase.clear();
        for (offset, term) in terms[start..].iter().take(MAX_COUNTRY_TERMS).enumerate() {
            if offset > 0
                && !matches!(*term, "," | "." | ")" | "'" | "-")
                && !phrase.ends_with(['(', '\'', '-'])
            {
                phrase.push(' ');
            }
            phrase.push_str(term);
            if lexicon.is_country(&phrase) {
                flags[start..=start + offset].fill(true);
            }
        }
    }
    flags
}

/// Takes analyzer tokens for one citation. Retain explicit spaces for the
/// gazetteer regexes and Java's sequence-position calculation.
pub fn extract_citation_table(
    tokens: &[&str],
    _line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureTable {
    let mut parts = Vec::with_capacity(tokens.len());
    for &token in tokens {
        split_subdigits(token, &mut parts);
    }
    let tokens = parts.as_slice();
    let count = tokens.len();
    let journals = match_flags(count, lexicon.in_journal_positions(tokens));
    let abbreviated = match_flags(count, lexicon.in_abbrev_journal_positions(tokens));
    let conferences = match_flags(count, lexicon.in_conference_positions(tokens));
    let publishers = match_flags(count, lexicon.in_publisher_positions(tokens));
    let places = match_flags(count, lexicon.in_location_positions(tokens));
    let collaborations = match_flags(count, lexicon.in_collaboration_positions(tokens));
    // Build concatenated text + offsets ONCE for both identifiers and URLs.
    let mut joined = String::with_capacity(count * 6);
    let mut starts = Vec::with_capacity(count);
    for token in tokens {
        starts.push(joined.len());
        joined.push_str(token);
    }
    let mut identifiers = vec![false; count];
    mark_pattern_hits(&joined, &starts, &[&DOI, &ARXIV], &mut identifiers);
    let mut urls = vec![false; count];
    mark_pattern_hits(&joined, &starts, &[&URL], &mut urls);

    let mut table = FeatureTable::with_capacity(count, 30);
    for (i, text) in tokens.iter().enumerate() {
        let Some(text) = clean_token(text) else {
            continue;
        };
        table.push_lexical(&text);
        table.push_static(boundary(i == 0, i + 1 == count, LINE));
        table.push_statics(token_classes(&text, false));
        let first_name = lexicon.in_first_names(&text);
        let last_name = lexicon.in_last_names(&text);
        table.push_statics([
            flag(first_name || last_name),
            flag(lexicon.in_dictionary(&text)),
            flag(first_name),
            flag(last_name),
            flag(places[i]),
            flag(is_year(&text)),
            flag(is_month(&text)),
            flag(urls[i]),
            flag(collaborations[i]),
            flag(journals[i] || abbreviated[i]),
            flag(conferences[i]),
            flag(publishers[i]),
            flag(identifiers[i]),
            punct_type(&text),
        ]);
        table.push_usize(linear_scaling(i, count, 12));
        table.push_static("0");
    }
    table
}

pub fn extract_citation_features(
    tokens: &[&str],
    line_starts: &[bool],
    lexicon: &Lexicon,
) -> FeatureMatrix {
    extract_citation_table(tokens, line_starts, lexicon).into_matrix()
}

fn split_subdigits<'a>(text: &'a str, parts: &mut Vec<&'a str>) {
    let mut start = 0;
    let mut previous = ' ';
    for (offset, current) in text.char_indices() {
        if (previous.is_ascii_digit() && !current.is_ascii_digit())
            || (java_letter(previous) && current.is_ascii_digit())
        {
            parts.push(&text[start..offset]);
            start = offset;
        }
        previous = current;
    }
    parts.push(&text[start..]);
}

pub(crate) fn layout_parts(tokens: &[LayoutToken]) -> Vec<&str> {
    let mut parts = Vec::with_capacity(tokens.len());
    for token in tokens {
        parts.push(token.text.as_str());
        if has_layout_space(token) {
            parts.push(" ");
        }
        if token.new_line_after {
            parts.push("\n");
        }
    }
    parts
}

// The PDF crate stores whitespace as flags. pdfalto also appends a space to
// the final String on each line (except after hyphens), then a newline.
pub(crate) fn has_layout_space(token: &LayoutToken) -> bool {
    token.space_after || (token.new_line_after && !token.text.ends_with('-'))
}

use crate::metadata::{year_mentions, year_suffix};
use std::collections::HashMap;
use std::sync::OnceLock;

use nosco_models::{
    BibItem, BodyElement, Callout, CalloutKind, CalloutMatch, Document, Formula, Section,
};
use regex::Regex;

pub(crate) fn resolve(doc: &mut Document) {
    let mut ref_by_label: HashMap<String, Vec<String>> = HashMap::new();
    for (label, id) in doc.references.iter().filter_map(|bib| {
        let id = bib.id.clone()?;
        let label = bib.label.as_deref().map(normalize_label)?;
        (!label.is_empty()).then_some((label, id))
    }) {
        let ids = ref_by_label.entry(label).or_default();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }

    let fig_by_label: HashMap<String, String> = doc
        .figures
        .iter()
        .filter_map(|fig| {
            let id = fig.id.clone()?;
            let label = fig
                .label
                .as_deref()
                .and_then(extract_number_or_roman)
                .or_else(|| fig.header.as_deref().and_then(extract_number_or_roman))?;
            Some((label, id))
        })
        .collect();

    let tab_by_label: HashMap<String, String> = doc
        .tables
        .iter()
        .filter_map(|tab| {
            let id = tab.id.clone()?;
            let label = tab
                .label
                .as_deref()
                .and_then(extract_number_or_roman)
                .or_else(|| tab.header.as_deref().and_then(extract_number_or_roman))?;
            Some((label, id))
        })
        .collect();

    let mut formula_by_label = HashMap::new();
    collect_formulas(&doc.body, &mut formula_by_label);
    collect_formulas(&doc.annexes, &mut formula_by_label);

    let footnote_by_label: HashMap<String, String> = doc
        .footnotes
        .iter()
        .filter_map(|note| {
            let id = note.id.clone()?;
            let label = note.label.as_deref().map(normalize_label)?;
            (!label.is_empty()).then_some((label, id))
        })
        .collect();

    let ctx = ResolveCtx {
        references: &doc.references,
        ref_by_label,
        fig_by_label,
        fig_ids: doc.figures.iter().map(|f| f.id.clone()).collect(),
        tab_by_label,
        tab_ids: doc.tables.iter().map(|t| t.id.clone()).collect(),
        formula_by_label,
        footnote_by_label,
    };

    resolve_sections(&mut doc.body, &ctx);
    resolve_sections(&mut doc.annexes, &ctx);
}

struct ResolveCtx<'a> {
    references: &'a [BibItem],
    ref_by_label: HashMap<String, Vec<String>>,
    fig_by_label: HashMap<String, String>,
    fig_ids: Vec<Option<String>>,
    tab_by_label: HashMap<String, String>,
    tab_ids: Vec<Option<String>>,
    formula_by_label: HashMap<String, String>,
    footnote_by_label: HashMap<String, String>,
}

fn collect_formulas(sections: &[Section], out: &mut HashMap<String, String>) {
    for section in sections {
        for elem in &section.elements {
            if let BodyElement::Formula(Formula {
                id: Some(id),
                label: Some(label),
                ..
            }) = elem
            {
                let norm = normalize_label(label);
                if !norm.is_empty() {
                    out.entry(norm.clone()).or_insert_with(|| id.clone());
                    let base = norm.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                    if !base.is_empty() && base != norm {
                        out.entry(base.to_owned()).or_insert_with(|| id.clone());
                    }
                }
                if let Some(num) = extract_number_or_roman(label) {
                    out.entry(num).or_insert_with(|| id.clone());
                }
            }
        }
        collect_formulas(&section.subsections, out);
    }
}

fn numeric_groups(text: &str, ctx: &ResolveCtx<'_>) -> Option<Vec<Vec<String>>> {
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    let numeric =
        NUMERIC.get_or_init(|| Regex::new(r"^([0-9]{1,5})(?:\s*[-–—−]\s*([0-9]{1,5}))?$").unwrap());
    let text = text.trim().trim_matches(['[', ']', '(', ')']).trim();
    let ranges = text
        .split([',', ';'])
        .map(|part| {
            let captures = numeric.captures(part.trim())?;
            let first = captures[1].parse::<usize>().ok()?;
            let last = captures
                .get(2)
                .and_then(|value| value.as_str().parse().ok())
                .unwrap_or(first);
            (first > 0 && last >= first).then_some(first..=last)
        })
        .collect::<Option<Vec<_>>>()?;
    let mut seen = std::collections::HashSet::new();
    Some(
        ranges
            .into_iter()
            .flatten()
            .filter(|number| seen.insert(*number))
            .map(|number| {
                let key = number.to_string();
                if let Some(ids) = ctx.ref_by_label.get(&key) {
                    return ids.clone();
                }
                ctx.footnote_by_label
                    .get(&key)
                    .or_else(|| {
                        let item = ctx.references.get(number - 1)?;
                        item.label.is_none().then_some(item.id.as_ref()).flatten()
                    })
                    .cloned()
                    .into_iter()
                    .collect()
            })
            .collect(),
    )
}

fn bibliography_parts(text: &str) -> Vec<&str> {
    static YEAR_AT_END: OnceLock<Regex> = OnceLock::new();
    static AUTHOR_AT_START: OnceLock<Regex> = OnceLock::new();
    let year_at_end = YEAR_AT_END.get_or_init(|| {
        Regex::new(r"\b(?:18|19|20)\d{2}[a-z]?(?:\s*:\s*\d+(?:[-–]\d+)?)?\s*\)?\s*$")
            .expect("valid regex")
    });
    let author_at_start = AUTHOR_AT_START.get_or_init(|| {
        Regex::new(
            r"^\s*(?:(?:and|or)\s+)?\p{Lu}[\p{L}\p{M}\s.,&'’\-–]*\(?\b(?:18|19|20)\d{2}[a-z]?\b",
        )
        .expect("valid regex")
    });
    let mut start = 0;
    let mut parts = Vec::new();
    for (end, delimiter) in text.match_indices([',', ';']) {
        let next = end + delimiter.len();
        if delimiter == ";"
            || (year_at_end.is_match(&text[start..end]) && author_at_start.is_match(&text[next..]))
        {
            parts.push(&text[start..end]);
            start = next;
        }
    }
    parts.push(&text[start..]);
    parts
}

fn resolve_sections(sections: &mut [Section], ctx: &ResolveCtx<'_>) {
    for section in sections {
        for elem in &mut section.elements {
            if let BodyElement::Paragraph(paragraph) = elem {
                let mut expanded = Vec::with_capacity(paragraph.callouts.len());
                for mut callout in std::mem::take(&mut paragraph.callouts) {
                    if callout.span_in(&paragraph.text).is_none() {
                        continue;
                    }
                    // The model can mistake author-year and bracketed code citations for formulas.
                    if callout.kind == CalloutKind::Formula {
                        let text = callout.text.trim();
                        let code_label = text
                            .strip_prefix('[')
                            .and_then(|text| text.strip_suffix(']'))
                            .is_some_and(|key| {
                                is_citation_code(key.trim())
                                    && ctx.ref_by_label.contains_key(&normalize_label(text))
                            });
                        if code_label
                            || (extract_year(text).is_some()
                                && text.chars().any(char::is_alphabetic))
                        {
                            callout.kind = CalloutKind::Bibr;
                        }
                    }
                    let groups = if callout.kind == CalloutKind::Bibr {
                        numeric_groups(&callout.text, ctx).unwrap_or_else(|| {
                            bibliography_parts(&callout.text)
                                .into_iter()
                                .map(|text| resolve_bibr(text, ctx))
                                .collect()
                        })
                    } else {
                        vec![resolve_callout(&callout, ctx).into_iter().collect()]
                    };
                    let mut seen = std::collections::HashSet::new();
                    callout.target_ids = groups
                        .iter()
                        .flatten()
                        .filter(|id| seen.insert(*id))
                        .cloned()
                        .collect();
                    callout.target_match = if callout.target_ids.is_empty() {
                        CalloutMatch::Unmatched
                    } else if groups.iter().any(|ids| ids.len() > 1) {
                        CalloutMatch::Ambiguous
                    } else if groups.iter().any(Vec::is_empty) {
                        CalloutMatch::Partial
                    } else if groups.len() > 1 {
                        CalloutMatch::Multiple
                    } else {
                        CalloutMatch::Single
                    };
                    callout.target_groups = groups;
                    expanded.push(callout);
                }
                paragraph.callouts = expanded;
            }
        }
        resolve_sections(&mut section.subsections, ctx);
    }
}

fn resolve_callout(callout: &Callout, ctx: &ResolveCtx<'_>) -> Option<String> {
    match callout.kind {
        CalloutKind::Bibr => None,
        CalloutKind::Figure => resolve_numbered(&callout.text, &ctx.fig_by_label, &ctx.fig_ids),
        CalloutKind::Table => resolve_numbered(&callout.text, &ctx.tab_by_label, &ctx.tab_ids),
        CalloutKind::Formula => {
            if extract_year(&callout.text).is_some()
                && callout.text.chars().any(char::is_alphabetic)
            {
                return None;
            }
            let norm = normalize_label(&callout.text);
            ctx.formula_by_label.get(&norm).cloned().or_else(|| {
                let num = extract_number_or_roman(&callout.text)?;
                ctx.formula_by_label.get(&num).cloned()
            })
        }
        CalloutKind::Footnote => {
            let norm = normalize_label(&callout.text);
            ctx.footnote_by_label.get(&norm).cloned()
        }
    }
}

fn resolve_numbered(
    text: &str,
    by_label: &HashMap<String, String>,
    ordered_ids: &[Option<String>],
) -> Option<String> {
    let key = extract_number_or_roman(text)?;
    if let Some(id) = by_label.get(&key) {
        return Some(id.clone());
    }
    if let Ok(idx) = key.parse::<usize>()
        && idx >= 1
        && idx <= ordered_ids.len()
    {
        return ordered_ids[idx - 1].clone();
    }
    None
}

fn resolve_bibr(text: &str, ctx: &ResolveCtx<'_>) -> Vec<String> {
    let norm = normalize_label(text);
    if let Some(ids) = ctx.ref_by_label.get(&norm) {
        return ids.clone();
    }

    // Author-year matching: e.g. "(Smith et al., 2020a)" or "Wang (2008)".
    let (year, suffix) = year_mentions(text)
        .next()
        .map_or((None, None), |(year, suffix)| (Some(year), suffix));
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= 2 && word.contains(char::is_alphabetic))
        .map(|word| {
            if is_citation_code(word) {
                word.to_ascii_lowercase()
            } else {
                fold_surname(word)
            }
        })
        .filter(|w| {
            !matches!(
                w.as_str(),
                "et" | "al" | "and" | "see" | "cf" | "eg" | "ie" | "for" | "the" | "in" | "of"
            )
        })
        .collect();

    if words.is_empty() && year.is_none() {
        return Vec::new();
    }

    let mut best = None;
    let mut targets = Vec::new();
    for bib in ctx.references {
        let Some(id) = bib.id.as_deref() else {
            continue;
        };
        let bib_year = bib.date.as_ref().and_then(|d| d.year);
        let year_match = year.is_some() && bib_year == year;
        if year.is_some() && bib_year.is_some() && !year_match {
            continue;
        }
        let first_author_match = bib
            .authors
            .first()
            .and_then(|a| a.last_name.as_deref().or(a.raw_name.as_deref()))
            .is_some_and(|last| surname_matches(last, &words));
        let any_author_match = first_author_match
            || (year_match
                && bib.authors.iter().skip(1).take(2).any(|a| {
                    a.last_name
                        .as_deref()
                        .or(a.raw_name.as_deref())
                        .is_some_and(|last| surname_matches(last, &words))
                }));
        if !any_author_match {
            continue;
        }
        let suffix_match = if let Some(suffix) = suffix {
            let bib_suffix = bib
                .date
                .as_ref()
                .and_then(|date| year_suffix(&date.raw, year))
                .or_else(|| year_suffix(&bib.raw_citation, year));
            if bib_suffix.is_some_and(|bib_suffix| bib_suffix != suffix) {
                continue;
            }
            bib_suffix == Some(suffix)
        } else {
            false
        };
        let second_author_bonus = usize::from(
            first_author_match
                && bib
                    .authors
                    .get(1)
                    .and_then(|a| a.last_name.as_deref())
                    .is_some_and(|last| surname_matches(last, &words)),
        );
        let score = (
            suffix_match,
            (if first_author_match { 3 } else { 1 })
                + 2 * usize::from(year_match)
                + second_author_bonus,
        );
        if best.is_none_or(|best_score| score > best_score) {
            best = Some(score);
            targets.clear();
        }
        if best == Some(score) && !targets.iter().any(|target| target == id) {
            targets.push(id.to_owned());
        }
    }
    targets
}

fn is_citation_code(text: &str) -> bool {
    let stem = text.trim_end_matches(|ch: char| ch.is_ascii_digit());
    stem.len() < text.len()
        && !stem.is_empty()
        && stem.bytes().all(|byte| byte.is_ascii_uppercase())
}

fn surname_matches(raw_last: &str, callout_words: &[String]) -> bool {
    if is_citation_code(raw_last) {
        return callout_words
            .iter()
            .any(|word| word.eq_ignore_ascii_case(raw_last));
    }
    let folded = fold_surname(raw_last);
    if folded.len() >= 2 && callout_words.iter().any(|w| w == &folded) {
        return true;
    }
    raw_last
        .split(|c: char| !c.is_alphabetic())
        .filter(|part| part.len() >= 3)
        .map(fold_surname)
        .any(|part| callout_words.iter().any(|w| w == &part))
}

fn fold_surname(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ē' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
            'ñ' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ł' => 'l',
            'ý' | 'ÿ' => 'y',
            _ => c,
        })
        .collect()
}

fn normalize_label(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '.' | ',' | ':' | ';' | ' '))
        .trim()
        .to_lowercase()
}

fn extract_year(text: &str) -> Option<i32> {
    year_mentions(text).next().map(|(year, _)| year)
}

fn extract_number_or_roman(text: &str) -> Option<String> {
    static LABEL_RE: OnceLock<Regex> = OnceLock::new();
    let re = LABEL_RE.get_or_init(|| {
        Regex::new(r"(?i)\b((?:s|e)?\d+(?:\.\d+)?)[a-z]?\b|\b([ivxlcdm]{1,5})\b")
            .expect("valid regex")
    });
    for cap in re.captures_iter(text) {
        if let Some(m) = cap.get(1) {
            let s = m.as_str().to_lowercase();
            // Strip leading 'e' from "Extended Data" if only numeric lookup needed, keep 's' for S1.
            return Some(s);
        }
        if let Some(m) = cap.get(2) {
            let s = m.as_str().to_lowercase();
            if matches!(
                s.as_str(),
                "i" | "ii" | "iii" | "iv" | "v" | "vi" | "vii" | "viii" | "ix" | "x" | "xi" | "xii"
            ) {
                return Some(s);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use nosco_models::{Date, Figure, Paragraph, Person, Table};

    #[test]
    fn matches_citation_codes_without_discarding_digits() {
        assert!(is_citation_code("CW1"));
        assert!(surname_matches("CW1", &["cw1".into()]));
        assert!(surname_matches("REN21", &["ren21".into()]));
        assert!(!surname_matches("CW1", &["cw2".into()]));
        assert!(!surname_matches("R2", &["r".into()]));

        let mut doc = Document {
            references: vec![BibItem {
                id: Some("code".into()),
                label: Some("[CW1]".into()),
                ..Default::default()
            }],
            body: vec![Section {
                elements: vec![BodyElement::Paragraph(Paragraph {
                    text: "[CW1]".into(),
                    callouts: vec![Callout {
                        kind: CalloutKind::Formula,
                        text: "[CW1]".into(),
                        start: 0,
                        end: 5,
                        ..Default::default()
                    }],
                    ..Default::default()
                })],
                ..Default::default()
            }],
            ..Default::default()
        };
        resolve(&mut doc);
        let BodyElement::Paragraph(paragraph) = &doc.body[0].elements[0] else {
            panic!("expected a paragraph");
        };
        let callout = &paragraph.callouts[0];
        assert_eq!(callout.kind, CalloutKind::Bibr);
        assert_eq!(callout.target_ids, ["code"]);
    }

    #[test]
    fn resolves_year_suffixes_from_dates_and_raw_citations() {
        let reference = |id: &str, raw: &str, citation: &str| BibItem {
            id: Some(id.into()),
            authors: vec![Person {
                last_name: Some("Shen".into()),
                ..Default::default()
            }],
            date: Some(Date {
                year: Some(2023),
                raw: raw.into(),
                ..Default::default()
            }),
            raw_citation: citation.into(),
            ..Default::default()
        };
        let refs = [
            reference("a", "2023a", ""),
            reference("b", "2023", "Shen (2023b). A study."),
        ];
        let ctx = ResolveCtx {
            references: &refs,
            ref_by_label: HashMap::new(),
            fig_by_label: HashMap::new(),
            fig_ids: vec![],
            tab_by_label: HashMap::new(),
            tab_ids: vec![],
            formula_by_label: HashMap::new(),
            footnote_by_label: HashMap::new(),
        };
        assert_eq!(resolve_bibr("Shen et al., 2023B", &ctx), ["b"]);
        assert_eq!(resolve_bibr("Shen (2023a)", &ctx), ["a"]);
        assert!(resolve_bibr("Shen (2023c)", &ctx).is_empty());
        assert_eq!(resolve_bibr("Shen (2023)", &ctx), ["a", "b"]);
    }

    #[test]
    fn resolves_numeric_and_author_year_and_figure_table_callouts() {
        let mut doc = Document {
            references: vec![
                BibItem {
                    id: Some("b0".into()),
                    label: Some("[1]".into()),
                    authors: vec![Person {
                        last_name: Some("Wang".into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(2008),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                BibItem {
                    id: Some("b1".into()),
                    label: Some("[2]".into()),
                    authors: vec![Person {
                        last_name: Some("Smith".into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(2020),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            figures: vec![Figure {
                id: Some("fig_0".into()),
                label: Some("1".into()),
                ..Default::default()
            }],
            tables: vec![Table {
                id: Some("tab_0".into()),
                label: Some("II".into()),
                ..Default::default()
            }],
            body: vec![Section {
                elements: vec![
                    BodyElement::Paragraph(Paragraph {
                        text: "See [1], (Smith et al., 2020), Fig. 1, Table II, Eq. (3).".into(),
                        callouts: vec![
                            Callout {
                                kind: CalloutKind::Bibr,
                                text: "[1]".into(),
                                start: 4,
                                end: 7,
                                ..Default::default()
                            },
                            Callout {
                                kind: CalloutKind::Bibr,
                                text: "(Smith et al., 2020)".into(),
                                start: 9,
                                end: 29,
                                ..Default::default()
                            },
                            Callout {
                                kind: CalloutKind::Figure,
                                text: "Fig. 1".into(),
                                start: 31,
                                end: 37,
                                ..Default::default()
                            },
                            Callout {
                                kind: CalloutKind::Table,
                                text: "Table II".into(),
                                start: 39,
                                end: 47,
                                ..Default::default()
                            },
                            Callout {
                                kind: CalloutKind::Formula,
                                text: "Eq. (3)".into(),
                                start: 49,
                                end: 56,
                                ..Default::default()
                            },
                        ],
                        bboxes: Vec::new(),
                    }),
                    BodyElement::Formula(Formula {
                        id: Some("formula_0".into()),
                        label: Some("(3)".into()),
                        text: "E = mc^2".into(),
                        bboxes: Vec::new(),
                    }),
                ],
                ..Default::default()
            }],
            ..Default::default()
        };

        resolve(&mut doc);

        let BodyElement::Paragraph(p) = &doc.body[0].elements[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(p.callouts[0].target_ids, ["b0"]);
        assert_eq!(p.callouts[1].target_ids, ["b1"]);
        assert_eq!(p.callouts[2].target_ids, ["fig_0"]);
        assert_eq!(p.callouts[3].target_ids, ["tab_0"]);
        assert_eq!(p.callouts[4].target_ids, ["formula_0"]);
    }

    #[test]
    fn splits_semicolon_citations_and_strips_subfigure_panels() {
        let mut doc = Document {
            references: vec![
                BibItem {
                    id: Some("b0".into()),
                    authors: vec![Person {
                        last_name: Some("Müller".into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(2019),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                BibItem {
                    id: Some("b1".into()),
                    authors: vec![Person {
                        last_name: Some("Smith".into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(2020),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            figures: vec![Figure {
                id: Some("fig_1".into()),
                label: Some("2".into()),
                ..Default::default()
            }],
            body: vec![Section {
                elements: vec![BodyElement::Paragraph(Paragraph {
                    text: "Prior work (Muller 2019; Smith et al., 2020a) and Fig. 2b.".into(),
                    callouts: vec![
                        Callout {
                            kind: CalloutKind::Bibr,
                            text: "(Muller 2019; Smith et al., 2020a)".into(),
                            start: 11,
                            end: 45,
                            ..Default::default()
                        },
                        Callout {
                            kind: CalloutKind::Figure,
                            text: "Fig. 2b".into(),
                            start: 50,
                            end: 57,
                            ..Default::default()
                        },
                    ],
                    bboxes: Vec::new(),
                })],
                ..Default::default()
            }],
            ..Default::default()
        };

        resolve(&mut doc);

        let BodyElement::Paragraph(p) = &doc.body[0].elements[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(p.callouts.len(), 2);
        assert_eq!(p.callouts[0].text, "(Muller 2019; Smith et al., 2020a)");
        assert_eq!(p.callouts[0].target_ids, ["b0", "b1"]);
        assert_eq!(p.callouts[0].target_match, CalloutMatch::Multiple);
        assert_eq!(p.callouts[1].target_ids, ["fig_1"]);
    }

    #[test]
    fn splits_numeric_lists_and_reclassifies_author_year_formulas() {
        let mut doc = Document {
            references: vec![
                BibItem {
                    id: Some("b0".into()),
                    authors: vec![Person {
                        last_name: Some("Sutskever".into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(2014),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                BibItem {
                    id: Some("b1".into()),
                    label: Some("2".into()),
                    ..Default::default()
                },
            ],
            body: vec![Section {
                elements: vec![BodyElement::Paragraph(Paragraph {
                    text: "See [1, 2] and Sutskever et al. (2014).".into(),
                    callouts: vec![
                        Callout {
                            kind: CalloutKind::Bibr,
                            text: "[1, 2]".into(),
                            start: 4,
                            end: 10,
                            ..Default::default()
                        },
                        Callout {
                            kind: CalloutKind::Formula,
                            text: "Sutskever et al. (2014)".into(),
                            start: 15,
                            end: 38,
                            ..Default::default()
                        },
                    ],
                    bboxes: Vec::new(),
                })],
                ..Default::default()
            }],
            ..Default::default()
        };

        resolve(&mut doc);

        let BodyElement::Paragraph(p) = &doc.body[0].elements[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(p.callouts.len(), 2);
        assert_eq!(p.callouts[0].target_ids, ["b0", "b1"]);
        assert_eq!(p.callouts[1].kind, CalloutKind::Bibr);
        assert_eq!(p.callouts[1].target_ids, ["b0"]);
    }

    #[test]
    fn splits_comma_separated_author_year_callouts_with_byte_offsets() {
        let text = "Déjà vu (Müller et al., 2019:12–14, Smith & Lee, 2020a; Öberg 2021)";
        let start = text.find('(').unwrap();
        let mut doc = Document {
            references: [("Müller", 2019), ("Smith", 2020), ("Öberg", 2021)]
                .into_iter()
                .enumerate()
                .map(|(index, (name, year))| BibItem {
                    id: Some(format!("b{index}")),
                    authors: vec![Person {
                        last_name: Some(name.into()),
                        ..Default::default()
                    }],
                    date: Some(Date {
                        year: Some(year),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .collect(),
            body: vec![Section {
                elements: vec![BodyElement::Paragraph(Paragraph {
                    text: text.into(),
                    callouts: vec![Callout {
                        kind: CalloutKind::Bibr,
                        text: text[start..].into(),
                        start,
                        end: text.len(),
                        ..Default::default()
                    }],
                    bboxes: Vec::new(),
                })],
                ..Default::default()
            }],
            ..Default::default()
        };

        resolve(&mut doc);

        let BodyElement::Paragraph(paragraph) = &doc.body[0].elements[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(paragraph.callouts.len(), 1);
        let callout = &paragraph.callouts[0];
        assert_eq!(callout.span_in(text), Some(&text[start..]));
        assert_eq!(callout.target_ids, ["b0", "b1", "b2"]);
    }

    #[test]
    fn resolves_ranges_and_keeps_duplicate_labels_as_alternatives() {
        let references = [5, 6, 6, 7, 8, 9]
            .into_iter()
            .enumerate()
            .map(|(index, number)| BibItem {
                id: Some(format!("b{index}")),
                label: Some(number.to_string()),
                ..Default::default()
            })
            .collect();
        let text = "[5–7] [5-7] [5, 7-9]";
        let mut doc = Document {
            references,
            body: vec![Section {
                elements: vec![BodyElement::Paragraph(Paragraph {
                    text: text.into(),
                    callouts: ["[5–7]", "[5-7]", "[5, 7-9]"]
                        .into_iter()
                        .map(|citation| {
                            let start = text.find(citation).unwrap();
                            Callout {
                                text: citation.into(),
                                start,
                                end: start + citation.len(),
                                ..Default::default()
                            }
                        })
                        .collect(),
                    ..Default::default()
                })],
                ..Default::default()
            }],
            ..Default::default()
        };
        resolve(&mut doc);
        let BodyElement::Paragraph(paragraph) = &doc.body[0].elements[0] else {
            panic!("expected paragraph");
        };
        for callout in &paragraph.callouts[..2] {
            assert_eq!(callout.target_ids, ["b0", "b1", "b2", "b3"]);
            assert_eq!(callout.target_match, CalloutMatch::Ambiguous);
            assert_eq!(callout.target_groups[1], ["b1", "b2"]);
        }
        assert_eq!(paragraph.callouts[2].target_ids, ["b0", "b3", "b4", "b5"]);
        assert_eq!(paragraph.callouts[2].target_match, CalloutMatch::Multiple);
    }
}

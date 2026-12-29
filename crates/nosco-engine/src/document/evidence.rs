use super::*;
use nosco_lexicon::Lexicon;
use nosco_models::{Date, IdentifierCandidate, InspectResult, SampledParagraph, SchemaVersion};
use nosco_pdf::{GraphicKind, PdfLink};

/// Inspect a PDF without loading CRF models. The caller controls the page sample.
pub fn inspect_pdf_file(
    path: &Path,
    options: ExtractOptions,
) -> Result<InspectResult, EngineError> {
    let layout = extract_from_file_with_options(path, options)?;
    Ok(inspect_layout(
        &layout,
        path.file_stem().and_then(|stem| stem.to_str()),
    ))
}

pub fn inspect_pdf_bytes(
    bytes: &[u8],
    options: ExtractOptions,
) -> Result<InspectResult, EngineError> {
    Ok(inspect_layout(
        &extract_from_bytes_with_options(bytes, options)?,
        None,
    ))
}

pub fn inspect_layout(layout: &LayoutDocument, file_stem: Option<&str>) -> InspectResult {
    let lexicon = Lexicon::empty();
    let zones = vec![Zone::Other; layout.lines.len()];
    let (furniture, badge) = detect_furniture_and_badges(layout, &lexicon);
    let frontmatter = Frontmatter::detect(layout, &zones, &lexicon);
    let segments = Segmented {
        layout,
        zones,
        starts: Vec::new(),
        furniture,
        badge,
        frontmatter,
        lead_override: Vec::new(),
    };
    let mut header = Header::default();
    let links = frontmatter_links(layout, &segments.frontmatter);
    let identifier_candidates =
        select_header_evidence(&mut header, &segments, file_stem, &links, "", &lexicon);

    let raw_person = |name: &str| Person {
        raw_name: Some(name.trim().to_owned()),
        ..Default::default()
    };
    if let Some((names, editors)) = segments
        .frontmatter
        .book_metadata
        .as_ref()
        .and_then(|book| book.names.as_ref())
    {
        let people = if *editors {
            &mut header.editors
        } else {
            &mut header.authors
        };
        people.push(raw_person(names));
    } else if let Some((_, editors)) = segments.frontmatter.edited_title_page() {
        header.editors.push(raw_person(&editors));
    } else {
        header.authors = layout
            .metadata
            .xmp
            .get("dc:creator")
            .into_iter()
            .flatten()
            .filter(|name| plausible_metadata_author(name))
            .map(|name| raw_person(name))
            .collect();
        // A partial byline must not truncate a more complete creator list.
        if let Some(page) = segments.frontmatter.primary()
            && let Some(byline) = byline::find(segments.frontmatter.text(page))
            && byline.rows.len() >= header.authors.len()
        {
            header.authors = byline.rows.into_iter().map(|(person, _)| person).collect();
        }
        if header.authors.is_empty()
            && let Some(names) = layout
                .metadata
                .author
                .as_deref()
                .filter(|name| plausible_metadata_author(name))
        {
            header.authors.push(raw_person(names));
        }
    }
    if let Some(keywords) = &layout.metadata.keywords {
        header.keywords = keywords
            .split([',', ';'])
            .map(str::trim)
            .filter(|term| !term.is_empty())
            .map(str::to_owned)
            .collect();
    }
    apply_xmp_imprint(&mut header, layout);
    finish_publication_date(&mut header, layout, &segments.frontmatter, Vec::new());

    let sampled_paragraphs: Vec<_> = (0..layout.blocks.len())
        .filter_map(|index| {
            let block = &layout.blocks[index];
            let text = compact(&layout.block_text(index));
            (!text.is_empty()).then_some(SampledParagraph {
                page: block.page,
                text,
            })
        })
        .collect();
    let sampled_text_chars = sampled_paragraphs
        .iter()
        .map(|paragraph| paragraph.text.chars().count())
        .sum();
    let is_scanned = sampled_text_chars == 0
        && layout
            .graphics
            .iter()
            .any(|graphic| graphic.kind == GraphicKind::Image);
    InspectResult {
        schema_version: SchemaVersion,
        extraction: layout.extraction_summary(),
        is_scanned,
        sampled_text_chars,
        sampled_paragraphs,
        header,
        identifier_candidates,
    }
}

pub(super) fn frontmatter_links(
    layout: &LayoutDocument,
    frontmatter: &Frontmatter,
) -> Vec<PdfLink> {
    let mut links = layout
        .links
        .iter()
        .filter(|link| {
            link.page <= HEADER_SAMPLE_PAGES && !frontmatter.withdrawal_notices.contains(&link.page)
        })
        .cloned()
        .collect::<Vec<_>>();
    links.sort_by_key(|link| (Some(link.page) != frontmatter.primary(), link.page));
    links
}

pub(super) fn select_header_evidence(
    header: &mut Header,
    segments: &Segmented<'_>,
    file_stem: Option<&str>,
    links: &[PdfLink],
    raw: &str,
    lexicon: &Lexicon,
) -> Vec<IdentifierCandidate> {
    let layout = segments.layout;
    let frontmatter = &segments.frontmatter;
    let candidate_pages = || {
        frontmatter
            .candidates
            .iter()
            .filter_map(|number| layout.page(*number))
    };
    let repair = |text| repair_metadata_text(text, lexicon);
    let embedded = [layout.metadata.title.as_deref(), xmp(layout, "dc:title")];
    let embedded_titles = embedded
        .into_iter()
        .flatten()
        .map(compact)
        .map(repair)
        .map(|title| clean_title(&title).to_owned())
        .filter(|title| {
            usable_embedded_title(title)
                && !repeated_title(title)
                && file_stem.is_none_or(|stem| !stem.eq_ignore_ascii_case(title))
        })
        .collect::<Vec<_>>();
    let title_ok = |title: &String| {
        plausible_title(title) && !repeated_title(title) && !unresolved_tracked_title(title)
    };
    let page_title = |page| {
        recover_title_from_page(layout, segments, page, lexicon)
            .map(repair)
            .filter(title_ok)
    };
    let modeled = header.title.take().map(repair);

    let mut candidates = Vec::new();
    if let Some(book) = &frontmatter.book_metadata {
        let recovered = layout
            .page(book.half_title_page)
            .into_iter()
            .chain(candidate_pages().filter(|page| page.number < book.copyright_page))
            .filter_map(page_title)
            .find(|title| !frontmatter.is_book_series_title(title));
        let modeled = modeled
            .filter(title_ok)
            .filter(|title| !frontmatter.is_book_series_title(title))
            .map(|title| {
                if let Some(lead) = &recovered
                    && let Some(rest) = title
                        .strip_prefix(lead)
                        .and_then(|rest| rest.strip_suffix(lead))
                    && !rest.trim().is_empty()
                {
                    return format!("{lead}: {}", rest.trim());
                }
                title
            });
        candidates.extend(modeled.map(|title| (50, title)));
        let editor_credit = book.names.as_ref().is_some_and(|(_, editor)| *editor);
        candidates.push((
            if editor_credit { 45 } else { 10 },
            repair(book.title.clone()),
        ));
        candidates.extend(recovered.map(|title| (40, title)));
    } else {
        let page_titles: Vec<String> = candidate_pages().filter_map(page_title).collect();
        let modeled = modeled
            .map(|title| {
                if let Some(value) = embedded.into_iter().flatten().find(|value| {
                    usable_embedded_title(value) && repairs_uppercase_spacing(&title, value)
                }) {
                    repair(compact(value))
                } else {
                    restore_tracked_title(title, |word| lexicon.in_dictionary(word))
                }
            })
            .filter(title_ok)
            .map(|title| {
                // If the header CRF captured only a partial line of a multi-line title,
                // expand to the full page-recovered title when it strictly contains
                // the CRF title as a prefix or suffix. Avoid expanding complete titles
                // into journal masthead prefixes.
                let m_norm = alphanumeric_key(&title);
                // The model can include a journal masthead or footer. Trust
                // the embedded title when it accounts for most of the text
                // and removes a prefix, never just a possible subtitle.
                if let Some(article) = embedded_titles.iter().find(|t| {
                    let key = alphanumeric_key(t);
                    key.len() >= 16
                        && (key.len() * 2 >= m_norm.len() || m_norm.starts_with("journalof"))
                        && (key == m_norm || m_norm.find(&key).is_some_and(|offset| offset > 0))
                }) {
                    return article.clone();
                }
                let words = title.split_whitespace().count();
                let looks_truncated = words <= 6
                    || title.chars().next().is_some_and(char::is_lowercase)
                    || title.ends_with([':', '-', '–', '—']);
                if m_norm.len() >= 8
                    && let Some(full) = page_titles.iter().find(|cand| {
                        let c_norm = alphanumeric_key(cand);
                        let matches_embedded = embedded_titles
                            .iter()
                            .any(|e| alphanumeric_key(e) == c_norm);
                        (looks_truncated || matches_embedded)
                            && c_norm.len() > m_norm.len() + 3
                            && c_norm.len() <= m_norm.len() * 4
                            && (c_norm.starts_with(&m_norm) || c_norm.ends_with(&m_norm))
                    })
                {
                    return full.clone();
                }
                title
            });
        candidates.extend(modeled.map(|title| (50, title)));
        candidates.extend(page_titles.into_iter().map(|title| (40, title)));
        candidates.extend(
            frontmatter
                .edited_title_page()
                .map(|(title, _)| (15, repair(title))),
        );
    }
    candidates.extend(embedded_titles.iter().cloned().map(|title| (20, title)));
    // A repository cover can corroborate an otherwise unremarkable
    // body-size title on the first page of the manuscript.
    if candidates.is_empty()
        && let Some(page) = frontmatter.primary()
        && page > 1
        && repository_cover(frontmatter.text(1))
    {
        let cover = frontmatter.text(1).to_lowercase();
        if let Some(title) = frontmatter
            .text(page)
            .lines()
            .take(10)
            .map(str::trim)
            .find(|line| {
                line.split_whitespace().count() >= 5
                    && plausible_title(line)
                    && cover.contains(&line.to_lowercase())
            })
        {
            candidates.push((10, title.to_string()));
        }
    }

    let identifier_candidates = apply_identifiers(header, layout, frontmatter, links, raw);
    if let Some((_, title)) = frontmatter
        .primary()
        .and_then(|page| rfc_frontmatter(frontmatter.text(page)))
    {
        let title = repair(title);
        if !title.is_empty() {
            candidates.push((60, title));
        }
    }
    if let Some(doi) = &header.doi {
        candidates.extend(
            embedded_titles
                .iter()
                .filter_map(|title| {
                    frontmatter
                        .nist_report_pages(doi)
                        .find_map(|page| nist_report_title(title, page))
                })
                .map(|title| (70, title)),
        );
    }
    candidates.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    header.title = candidates.into_iter().next().map(|(_, title)| title);
    identifier_candidates
}

pub(super) fn finish_publication_date(
    header: &mut Header,
    layout: &LayoutDocument,
    frontmatter: &Frontmatter,
    candidates: Vec<(u8, Date)>,
) {
    if let Some(book) = &frontmatter.book_metadata {
        header.dates.clear();
        header.publication_date = book
            .date
            .clone()
            .or_else(|| embedded_date(layout, &["prism:publicationDate", "dc:date"]));
    } else {
        header.publication_date = header_publication_date(header, layout, frontmatter, candidates);
    }
}

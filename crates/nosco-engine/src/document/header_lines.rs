//! Identify bylines, editorial sidebars and acknowledgements in the header.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderSidebarRole {
    Normal,
    Editor,
    Skip,
}

pub(super) fn classify_header_lines(
    layout: &LayoutDocument,
    indices: &[usize],
    lexicon: &nosco_lexicon::Lexicon,
    dominant: f64,
) -> (Vec<HeaderSidebarRole>, HashSet<usize>) {
    static SIDEBAR_EDITOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:edited\s+by|academic\s+editors?|handling\s+editors?)\s*:?$").unwrap()
    });
    static SIDEBAR_SKIP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:reviewed\s+by|peer\s+review(?:ed\s+by)?|citation|how\s+to\s+cite|\*?\s*correspondence|for\s+correspondence|received|revised|accepted|published|copyright|specialty\s+section|competing\s+interests?)\s*:?$").unwrap()
    });
    static SIDEBAR_SKIP_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:reviewed\s+by\s*:|citation\s*:|how\s+to\s+cite\s*:|\*?\s*correspondence\s*:|for\s+correspondence\s*:)").unwrap()
    });
    static SIDEBAR_EDITOR_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:edited\s+by\s*:|academic\s+editors?\s*:|handling\s+editors?\s*:)")
            .unwrap()
    });

    let mut ack_blocks = HashSet::new();
    let mut seen_blocks: Vec<(usize, usize, f64, f64)> = Vec::new();
    let mut roles = vec![HeaderSidebarRole::Normal; indices.len()];
    let mut state = HeaderSidebarRole::Normal;
    let mut state_col_x: Option<f64> = None;
    let mut pos = 0;

    while pos < indices.len() {
        let line_idx = layout.tokens[indices[pos]].line_idx;
        let start = pos;
        while pos < indices.len() && layout.tokens[indices[pos]].line_idx == line_idx {
            pos += 1;
        }
        let line = &layout.lines[line_idx];
        let page_width = layout
            .pages
            .get(line.page.saturating_sub(1))
            .map_or(612.0, |p| p.width.max(1.0));
        let text = render(layout, &indices[start..pos], lexicon, false).text;
        let trimmed = text.trim();

        let size = line_font_size(layout, line_idx);
        if is_acknowledgement_line(trimmed) {
            ack_blocks.insert(line.block_idx);
        }
        if seen_blocks.last().is_none_or(|b| b.0 != line.block_idx) {
            seen_blocks.push((line.block_idx, line.page, line.bbox.y, size));
        }
        // A new page, main column, or prominent heading ends the sidebar.
        if state_col_x.is_some_and(|x| (line.bbox.x - x).abs() > page_width * 0.14)
            || (start > 0 && layout.tokens[indices[start - 1]].page != line.page)
            || ABSTRACT.is_match(trimmed)
            || size >= dominant * 1.28
        {
            state = HeaderSidebarRole::Normal;
            state_col_x = None;
        }
        let editor_label = SIDEBAR_EDITOR.is_match(trimmed);
        if editor_label || SIDEBAR_EDITOR_PREFIX.is_match(trimmed) {
            state = HeaderSidebarRole::Editor;
            state_col_x = Some(line.bbox.x);
        } else if SIDEBAR_SKIP.is_match(trimmed) || SIDEBAR_SKIP_PREFIX.is_match(trimmed) {
            state = HeaderSidebarRole::Skip;
            state_col_x = Some(line.bbox.x);
        }
        roles[start..pos].fill(if editor_label {
            HeaderSidebarRole::Skip
        } else {
            state
        });
    }

    // If a footnote block in the lower portion of the title page is an
    // acknowledgement, subsequent footnote-sized blocks below it on the same
    // page are continuations of that acknowledgement footnote.
    let mut active_ack_page: Option<(usize, f64)> = None;
    for (block_idx, page, y, size) in seen_blocks {
        let page_h = layout
            .pages
            .get(page.saturating_sub(1))
            .map_or(792.0, |p| p.height.max(1.0));
        if ack_blocks.contains(&block_idx) && y >= page_h * 0.50 {
            active_ack_page = Some((page, size));
        } else if let Some((ack_page, ack_size)) = active_ack_page
            && page == ack_page
            && y >= page_h * 0.55
            && (ack_size == 0.0 || size <= ack_size * 1.12)
        {
            ack_blocks.insert(block_idx);
        }
    }
    (roles, ack_blocks)
}

fn is_acknowledgement_line(line: &str) -> bool {
    static ACK_LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:we\s+(?:are\s+(?:especially\s+|very\s+)?(?:grateful|indebted)\s+to|thank|gratefully\s+acknowledge|would\s+like\s+to\s+thank)|i\s+(?:thank|am\s+(?:grateful|indebted)\s+to|gratefully\s+acknowledge)|the\s+authors?\s+(?:thank|gratefully\s+acknowledge|are\s+grateful\s+to)|thanks?\s+(?:go\s+to|are\s+due\s+to)|helpful\s+comments|valuable\s+comments|useful\s+comments|illuminating\s+discussions|financial\s+support|research\s+assistance|grant\s+no\.?)\b").unwrap()
    });
    ACK_LINE.is_match(line)
}

pub(super) fn looks_like_institution_name(name: &str) -> bool {
    static INST_WORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:university|universitas|universit[äé]|institute|department|faculty|college|laboratory|hospital|school|academy|center|centre|foundation|corporation)\b").unwrap()
    });
    INST_WORD.is_match(name)
}

pub(super) fn recover_authors_below_title(
    layout: &LayoutDocument,
    segments: &Segmented<'_>,
    page: &PageInfo,
    title: &str,
    lexicon: &nosco_lexicon::Lexicon,
) -> Option<String> {
    let title_norm = alphanumeric_key(title);
    if title_norm.len() < 8 {
        return None;
    }
    let mut after_title = false;
    let mut author_lines: Vec<String> = Vec::new();
    for i in page.line_range.clone() {
        if segments.furniture[i] || segments.badge[i] {
            continue;
        }
        let line = &layout.lines[i];
        if line.bbox.y > page.height * 0.55 {
            continue;
        }
        let toks: Vec<_> = line
            .token_range
            .clone()
            .filter(|&j| layout.tokens.get(j).is_some_and(layout_visible))
            .collect();
        if toks.is_empty() {
            continue;
        }
        let text = compact(&render(layout, &toks, lexicon, false).text);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_norm = alphanumeric_key(trimmed);
        if !after_title {
            if line_norm.len() >= 6
                && (title_norm.contains(&line_norm) || line_norm.contains(&title_norm))
            {
                after_title = true;
            }
            continue;
        }
        // Still inside multi-line title?
        if author_lines.is_empty() && line_norm.len() >= 6 && title_norm.contains(&line_norm) {
            continue;
        }
        if ANONYMOUS_SUBMISSION.is_match(trimmed) {
            return None;
        }
        if ABSTRACT.is_match(trimmed)
            || FIRST_SECTION.is_match(trimmed)
            || NUMBERED_SECTION.is_match(trimmed)
            || trimmed.contains('@')
            || trimmed.contains("http")
            || looks_like_institution_name(trimmed)
            || is_acknowledgement_line(trimmed)
        {
            break;
        }
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() >= 2
            && words.len() <= 14
            && trimmed.len() <= 120
            && !trimmed.ends_with('.')
            && words
                .iter()
                .filter(|w| w.chars().next().is_some_and(char::is_uppercase))
                .count()
                * 2
                >= words.len()
        {
            author_lines.push(render_author_tokens(layout, &toks, lexicon));
            if author_lines.len() >= 6 {
                break;
            }
        } else if !author_lines.is_empty() {
            break;
        }
    }
    (!author_lines.is_empty()).then(|| author_lines.join(", "))
}

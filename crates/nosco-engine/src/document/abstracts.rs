//! Reconcile abstract predictions with printed line and block boundaries.
use super::*;

pub(super) fn trim_pre_abstract_box<'a>(
    layout: &LayoutDocument,
    indices: &'a [usize],
) -> &'a [usize] {
    if indices.len() < 30 {
        return indices;
    }
    let mut pos = 0;
    let mut seen_chars = 0usize;
    while pos < indices.len() {
        let line_idx = layout.tokens[indices[pos]].line_idx;
        let start = pos;
        while pos < indices.len() && layout.tokens[indices[pos]].line_idx == line_idx {
            pos += 1;
        }
        // The CRF can omit the heading token while retaining the rest of
        // an inline abstract, so check the beginning of the physical line.
        let line = &layout.lines[line_idx];
        let first = &layout.tokens[line.token_range.start];
        if seen_chars >= 40
            && first.text.eq_ignore_ascii_case("abstract")
            && indices.len() - start >= 20
        {
            return &indices[start..];
        }
        seen_chars += indices[start..pos]
            .iter()
            .map(|&i| layout.tokens[i].text.len())
            .sum::<usize>();
    }
    indices
}

// A line-numbered manuscript can have real numbers at line starts too.
// Require a consistent sequence and aligned margin before dropping any.
pub(super) fn strip_manuscript_numbers(layout: &LayoutDocument, indices: &[usize]) -> Vec<usize> {
    let Some(first) = indices.first().map(|&i| &layout.tokens[i]) else {
        return Vec::new();
    };
    let Ok(start) = first.text.parse::<u16>() else {
        return indices.to_vec();
    };
    let mut result = Vec::with_capacity(indices.len());
    let mut count = 0;
    for line in indices.chunk_by(|&a, &b| layout.tokens[a].line_idx == layout.tokens[b].line_idx) {
        let marker = &layout.tokens[line[0]];
        // The CRF may skip the section heading but include the following
        // paragraph. Check the physical line in the numbering gap.
        if count >= 5
            && marker.line_idx > 0
            && marker.text.parse::<usize>().ok() == Some(usize::from(start) + count + 1)
            && let [number, label] = layout.line_tokens(marker.line_idx - 1)
            && number.text.parse::<usize>().ok() == Some(usize::from(start) + count)
            && (label.text.eq_ignore_ascii_case("summary") || FIRST_SECTION.is_match(&label.text))
        {
            break;
        }
        if marker.text.parse::<usize>().ok() != Some(usize::from(start) + count)
            || (marker.bbox.x2() - first.bbox.x2()).abs() > 3.0
        {
            return indices.to_vec();
        }
        let text = &line[1..];
        if count >= 5
            && text.len() == 1
            && layout.tokens[text[0]].text.eq_ignore_ascii_case("summary")
        {
            break;
        }
        count += 1;
        result.extend_from_slice(text);
    }
    if count >= 5 { result } else { indices.to_vec() }
}

// A segmentation boundary can bisect a hyphenated word. Continue only
// along the same text column, ending at a complete sentence or heading.
pub(super) fn complete_broken_abstract(segments: &Segmented<'_>, tokens: &mut Vec<usize>) {
    let layout = segments.layout;
    let Some(last) = tokens.last().map(|&i| &layout.tokens[i]) else {
        return;
    };
    if !last.text.ends_with(['-', '‐']) {
        return;
    }
    let mut previous = &layout.lines[last.line_idx];
    let size = line_font_size(layout, last.line_idx);
    let mut end = tokens.len();
    for i in (last.line_idx + 1..layout.lines.len()).take(32) {
        let line = &layout.lines[i];
        if line.page != last.page
            || segments.badge[i]
            || segments.furniture[i]
            || (line.bbox.x - previous.bbox.x).abs() > size * 0.8
            || !(0.0..=size * 1.8).contains(&(line.bbox.y - previous.bbox.y))
            || (line_font_size(layout, i) - size).abs() > size * 0.05
        {
            break;
        }
        let start = tokens.len();
        tokens.extend(
            line.token_range
                .clone()
                .filter(|&j| layout_visible(&layout.tokens[j])),
        );
        if start == tokens.len()
            || (start == end
                && !layout.tokens[tokens[start]]
                    .text
                    .starts_with(char::is_lowercase))
        {
            break;
        }
        if layout.tokens[*tokens.last().unwrap()]
            .text
            .ends_with(['.', '!', '?'])
        {
            end = tokens.len();
        }
        previous = line;
    }
    tokens.truncate(end);
}

pub(super) fn trim_post_abstract_body_heading<'a>(
    layout: &LayoutDocument,
    indices: &'a [usize],
    lexicon: &nosco_lexicon::Lexicon,
) -> &'a [usize] {
    if indices.len() < 40 {
        return indices;
    }
    let first_block = layout.tokens[indices[0]].block_idx;
    let mut abs_sizes: Vec<f64> = indices
        .iter()
        .take(30)
        .map(|&i| layout.tokens[i].font_size)
        .filter(|&s| s > 0.0)
        .collect();
    abs_sizes.sort_unstable_by(f64::total_cmp);
    let abs_size = abs_sizes.get(abs_sizes.len() / 2).copied().unwrap_or(9.0);

    let mut pos = 0;
    let mut seen_chars = 0usize;
    while pos < indices.len() {
        let line_idx = layout.tokens[indices[pos]].line_idx;
        let block_idx = layout.tokens[indices[pos]].block_idx;
        let start = pos;
        while pos < indices.len() && layout.tokens[indices[pos]].line_idx == line_idx {
            pos += 1;
        }
        let line_text = render(layout, &indices[start..pos], lexicon, false).text;
        let trimmed = line_text.trim();
        if seen_chars >= 200
            && block_idx != first_block
            && (FIRST_SECTION.is_match(trimmed) || NUMBERED_SECTION.is_match(trimmed))
        {
            let lsize = line_font_size(layout, line_idx);
            let is_bold = indices[start..pos].iter().all(|&i| layout.tokens[i].bold);
            if lsize >= abs_size * 1.08 || (is_bold && trimmed.len() <= 40) {
                return &indices[..start];
            }
        }
        seen_chars += trimmed.chars().count();
    }
    indices
}

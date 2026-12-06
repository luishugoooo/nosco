//! GROBID/Wapiti feature extraction from analyzer tokens and PDF layout.

mod document;
pub mod factory;
mod text;

pub use document::*;
pub use text::*;

use std::borrow::Cow;
use std::fmt::Write as _;

/// Flat, arena-backed feature table implementing [`nosco_crf::Rows`] with zero per-cell allocations.
#[derive(Clone, Debug, Default)]
pub struct FeatureTable {
    arena: String,
    cells: Vec<Cell>,
    cols: usize,
    has_nul: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Cell {
    Static(&'static str),
    Arena { start: u32, len: u32 },
}

const STATIC_DIGITS: [&str; 21] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20",
];

impl FeatureTable {
    pub fn with_capacity(rows: usize, cols: usize) -> Self {
        Self {
            arena: String::with_capacity(rows.saturating_mul(24)),
            cells: Vec::with_capacity(rows.saturating_mul(cols)),
            cols,
            has_nul: false,
        }
    }

    pub fn len(&self) -> usize {
        self.cells.len().checked_div(self.cols).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn num_cols(&self) -> usize {
        if self.cells.is_empty() { 0 } else { self.cols }
    }

    #[inline]
    pub(crate) fn cell_str(&self, cell: Cell) -> &str {
        match cell {
            Cell::Static(s) => s,
            Cell::Arena { start, len } => {
                let s = start as usize;
                &self.arena[s..s + len as usize]
            }
        }
    }

    #[inline]
    pub fn get(&self, row: usize, col: usize) -> Option<&str> {
        if col >= self.cols {
            return None;
        }
        let cell = *self.cells.get(row * self.cols + col)?;
        Some(self.cell_str(cell))
    }

    #[inline]
    pub(crate) fn push_static(&mut self, value: &'static str) {
        self.cells.push(Cell::Static(value));
    }

    #[inline]
    pub(crate) fn push_statics<const N: usize>(&mut self, values: [&'static str; N]) {
        for value in values {
            self.cells.push(Cell::Static(value));
        }
    }

    #[inline]
    pub(crate) fn alloc_str(&mut self, value: &str) -> Cell {
        if value.as_bytes().contains(&0) {
            self.has_nul = true;
        }
        let start = self.arena.len() as u32;
        self.arena.push_str(value);
        Cell::Arena {
            start,
            len: value.len() as u32,
        }
    }

    #[inline]
    pub(crate) fn push_str(&mut self, value: &str) {
        let cell = self.alloc_str(value);
        self.cells.push(cell);
    }

    #[inline]
    pub(crate) fn push_usize(&mut self, value: usize) {
        if let Some(&s) = STATIC_DIGITS.get(value) {
            self.cells.push(Cell::Static(s));
        } else {
            let start = self.arena.len() as u32;
            let _ = write!(self.arena, "{value}");
            let len = (self.arena.len() as u32) - start;
            self.cells.push(Cell::Arena { start, len });
        }
    }

    #[inline]
    pub(crate) fn push_lowercase(&mut self, text: &str, text_cell: Cell) {
        if text.is_ascii() {
            if !text.bytes().any(|b| b.is_ascii_uppercase()) {
                self.cells.push(text_cell);
                return;
            }
            let start = self.arena.len() as u32;
            for b in text.bytes() {
                self.arena.push(b.to_ascii_lowercase() as char);
            }
            self.cells.push(Cell::Arena {
                start,
                len: text.len() as u32,
            });
        } else {
            let start = self.arena.len() as u32;
            self.arena.push_str(&text.to_lowercase());
            let len = (self.arena.len() as u32) - start;
            self.cells.push(Cell::Arena { start, len });
        }
    }

    #[inline]
    pub(crate) fn push_prefixes(&mut self, text: &str, base_start: u32) {
        if text.is_ascii() {
            let len = text.len();
            for n in 1..=4 {
                self.cells.push(Cell::Arena {
                    start: base_start,
                    len: len.min(n) as u32,
                });
            }
        } else {
            let mut ends = [text.len(); 4];
            for (idx, (byte_pos, _)) in text.char_indices().skip(1).take(4).enumerate() {
                ends[idx] = byte_pos;
            }
            for end in ends {
                self.cells.push(Cell::Arena {
                    start: base_start,
                    len: end as u32,
                });
            }
        }
    }

    #[inline]
    pub(crate) fn push_suffixes(&mut self, text: &str, base_start: u32) {
        let len = text.len();
        if text.is_ascii() {
            for n in 1..=4 {
                let take = len.min(n);
                self.cells.push(Cell::Arena {
                    start: base_start + (len - take) as u32,
                    len: take as u32,
                });
            }
        } else {
            let mut starts = [0usize; 4];
            for (idx, (byte_pos, _)) in text.char_indices().rev().take(4).enumerate() {
                starts[idx] = byte_pos;
            }
            for start in starts {
                self.cells.push(Cell::Arena {
                    start: base_start + start as u32,
                    len: (len - start) as u32,
                });
            }
        }
    }

    #[inline]
    pub(crate) fn push_lexical(&mut self, text: &str) {
        if text.as_bytes().contains(&0) {
            self.has_nul = true;
        }
        let base_start = self.arena.len() as u32;
        self.arena.push_str(text);
        let text_cell = Cell::Arena {
            start: base_start,
            len: text.len() as u32,
        };
        self.cells.push(text_cell);
        self.push_lowercase(text, text_cell);
        self.push_prefixes(text, base_start);
        self.push_suffixes(text, base_start);
    }

    pub(crate) fn last_row_cell(&self, col: usize) -> Option<&str> {
        let rows = self.len();
        if rows == 0 || col >= self.cols {
            return None;
        }
        Some(self.cell_str(self.cells[(rows - 1) * self.cols + col]))
    }

    pub(crate) fn set_last_row_static(&mut self, col: usize, value: &'static str) {
        let rows = self.len();
        if rows > 0 && col < self.cols {
            self.cells[(rows - 1) * self.cols + col] = Cell::Static(value);
        }
    }

    pub fn into_matrix(self) -> FeatureMatrix {
        if self.cols == 0 || self.cells.is_empty() {
            return FeatureMatrix::default();
        }
        let rows = self
            .cells
            .chunks_exact(self.cols)
            .map(|row| {
                row.iter()
                    .map(|&cell| self.cell_str(cell).to_owned())
                    .collect()
            })
            .collect();
        FeatureMatrix { rows }
    }
}

impl nosco_crf::Rows for FeatureTable {
    #[inline]
    fn len(&self) -> usize {
        FeatureTable::len(self)
    }

    #[inline]
    fn width(&self, _row: usize) -> usize {
        self.cols
    }

    #[inline]
    fn get(&self, row: usize, col: usize) -> Option<&str> {
        FeatureTable::get(self, row, col)
    }

    #[inline]
    fn is_nul_free(&self) -> bool {
        !self.has_nul
    }
}

/// Zero-copy row subset view into a [`FeatureTable`] (used by Figure/Table sub-decoders).
pub struct FeatureTableView<'a> {
    table: &'a FeatureTable,
    row_indices: Vec<usize>,
}

impl<'a> FeatureTableView<'a> {
    pub fn new(table: &'a FeatureTable, row_indices: Vec<usize>) -> Self {
        Self { table, row_indices }
    }

    pub fn len(&self) -> usize {
        self.row_indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.row_indices.is_empty()
    }
}

impl nosco_crf::Rows for FeatureTableView<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.row_indices.len()
    }

    #[inline]
    fn width(&self, _row: usize) -> usize {
        self.table.cols
    }

    #[inline]
    fn get(&self, row: usize, col: usize) -> Option<&str> {
        let actual = *self.row_indices.get(row)?;
        self.table.get(actual, col)
    }

    #[inline]
    fn is_nul_free(&self) -> bool {
        !self.table.has_nul
    }
}

/// One observation per row, with columns in the order expected by Wapiti.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeatureMatrix {
    pub rows: Vec<Vec<String>>,
}

impl FeatureMatrix {
    pub fn as_rows(&self) -> &[Vec<String>] {
        &self.rows
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn num_cols(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    pub fn to_wapiti_lines(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.join(" ")).collect()
    }
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn token_classes(text: &str, affiliation: bool) -> [&'static str; 3] {
    let mut digit = if affiliation {
        factory::affiliation_digit_class(text)
    } else {
        factory::digit_class(text)
    };
    let caps = match (digit, factory::capitalization(text), affiliation) {
        ("ALLDIGIT", _, _) => "NOCAPS",
        (_, "ALLCAPS", false) => "ALLCAP",
        (_, caps, _) => caps,
    };
    if affiliation && digit == "CONTAINSDIGITS" {
        digit = "CONTAINDIGIT";
    }
    [caps, digit, flag(factory::is_single_char(text))]
}

fn filtered(text: &str) -> bool {
    text.is_empty() || text.contains("@IMAGE") || text.contains("@PAGE")
}

fn whitespace_free(text: &str) -> Option<Cow<'_, str>> {
    if text.chars().any(char::is_whitespace) {
        let cleaned: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        (!cleaned.is_empty()).then_some(Cow::Owned(cleaned))
    } else {
        (!text.is_empty()).then_some(Cow::Borrowed(text))
    }
}

fn clean_token(text: &str) -> Option<Cow<'_, str>> {
    whitespace_free(text).filter(|text| !filtered(text))
}

fn boundary(start: bool, end: bool, labels: [&'static str; 3]) -> &'static str {
    labels[if start {
        0
    } else if end {
        2
    } else {
        1
    }]
}

const LINE: [&str; 3] = ["LINESTART", "LINEIN", "LINEEND"];
const BLOCK: [&str; 3] = ["BLOCKSTART", "BLOCKIN", "BLOCKEND"];

/// Whether the PDF token produces a feature row.
pub fn visible_layout_text(text: &str) -> bool {
    clean_token(text).is_some()
}

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Header;

pub const SCHEMA_VERSION: u32 = 2;

/// Serializes as the fixed integer version of this JSON contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u32", into = "u32")]
#[schemars(schema_with = "schema_version")]
pub struct SchemaVersion;

impl From<SchemaVersion> for u32 {
    fn from(_: SchemaVersion) -> Self {
        SCHEMA_VERSION
    }
}

impl TryFrom<u32> for SchemaVersion {
    type Error = &'static str;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        (version == SCHEMA_VERSION)
            .then_some(Self)
            .ok_or("unsupported Nosco JSON schema version")
    }
}

fn schema_version(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": "integer", "const": SCHEMA_VERSION })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionStatus {
    #[default]
    Complete,
    Partial,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PageFailure {
    /// One-based physical page number.
    pub page: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ExtractionSummary {
    pub physical_page_count: usize,
    /// Number of physical pages examined, including failures.
    pub sampled_pages: usize,
    pub failed_pages: Vec<PageFailure>,
    pub extraction_status: ExtractionStatus,
    /// Catalog labels in physical page order, or null when the PDF has no labels.
    pub page_labels: Option<Vec<String>>,
    pub xmp_diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalloutMatch {
    #[default]
    Unmatched,
    Single,
    Multiple,
    Ambiguous,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierKind {
    Doi,
    Isbn,
    Arxiv,
    Pmid,
    Pmcid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierOrigin {
    Xmp,
    Info,
    Frontmatter,
    Link,
    Cover,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IdentifierCandidate {
    pub kind: IdentifierKind,
    pub value: String,
    pub origin: IdentifierOrigin,
    pub page: Option<usize>,
    /// Higher values indicate stronger evidence within an identifier kind.
    pub rank: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SampledParagraph {
    pub page: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InspectResult {
    pub schema_version: SchemaVersion,
    #[serde(flatten)]
    pub extraction: ExtractionSummary,
    pub is_scanned: bool,
    pub sampled_text_chars: usize,
    pub sampled_paragraphs: Vec<SampledParagraph>,
    pub header: Header,
    pub identifier_candidates: Vec<IdentifierCandidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Inspect,
    Header,
    Fulltext,
    References,
    ParseCitation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PackMode {
    Compact,
    RawGrobid,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OperationCapability {
    pub operation: Operation,
    pub available: bool,
    pub required_assets: Vec<String>,
    pub optional_assets: Vec<String>,
    pub missing_assets: Vec<String>,
    pub missing_optional_assets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Capabilities {
    pub schema_version: SchemaVersion,
    pub version: String,
    pub models_home: Option<PathBuf>,
    pub pack_mode: PackMode,
    pub operations: Vec<OperationCapability>,
}

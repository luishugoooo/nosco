use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::RwLock,
};

use nosco_crf::{CrfModel, DecodeScratch, Rows};
use nosco_lexicon::Lexicon;
use nosco_models::{Capabilities, Operation, OperationCapability, PackMode, SchemaVersion};
use rayon::prelude::*;

use crate::EngineError;

const LEXICON_FILE: &str = "lexicon.glex";

/// The standard GROBID Wapiti models used by the cascade.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(usize)]
pub enum ModelKind {
    Date,
    NameHeader,
    NameCitation,
    AffiliationAddress,
    Citation,
    ReferenceSegmenter,
    Header,
    Segmentation,
    Fulltext,
    Figure,
    Table,
}

impl ModelKind {
    pub const ALL: [Self; 11] = [
        Self::Date,
        Self::NameHeader,
        Self::NameCitation,
        Self::AffiliationAddress,
        Self::Citation,
        Self::ReferenceSegmenter,
        Self::Header,
        Self::Segmentation,
        Self::Fulltext,
        Self::Figure,
        Self::Table,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::NameHeader => "name-header",
            Self::NameCitation => "name-citation",
            Self::AffiliationAddress => "affiliation-address",
            Self::Citation => "citation",
            Self::ReferenceSegmenter => "reference-segmenter",
            Self::Header => "header",
            Self::Segmentation => "segmentation",
            Self::Fulltext => "fulltext",
            Self::Figure => "figure",
            Self::Table => "table",
        }
    }

    pub fn wapiti_path(self) -> PathBuf {
        let subpath = match self {
            Self::NameHeader => "name/header",
            Self::NameCitation => "name/citation",
            other => other.slug(),
        };
        Path::new("models").join(subpath).join("model.wapiti")
    }

    pub fn compact_path(self) -> PathBuf {
        PathBuf::from(format!("{}.gcrf", self.slug()))
    }
}

impl fmt::Display for ModelKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

#[derive(Debug, Clone)]
pub struct ModelConversionStat {
    pub kind: ModelKind,
    pub input_bytes: u64,
    pub output_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ConversionReport {
    pub models: Vec<ModelConversionStat>,
    /// Total Wapiti model input bytes.
    pub total_input_bytes: u64,
    /// Total output bytes, including the lexicon.
    pub total_output_bytes: u64,
    pub lexicon_output_bytes: u64,
}

/// Builds a compact pack in the requested output directory.
pub fn convert_grobid_home(
    grobid_home: &Path,
    output_dir: &Path,
) -> Result<ConversionReport, EngineError> {
    fs::create_dir_all(output_dir).map_err(|source| EngineError::Io {
        path: output_dir.to_owned(),
        source,
    })?;
    let (models, lexicon_bytes) = rayon::join(
        || {
            ModelKind::ALL
                .par_iter()
                .map(|&kind| {
                    let input = grobid_home.join(kind.wapiti_path());
                    let output = output_dir.join(kind.compact_path());
                    let input_bytes = file_size(&input)?;
                    let model =
                        CrfModel::load_wapiti(&input).map_err(|source| EngineError::Model {
                            kind,
                            path: input.clone(),
                            source,
                        })?;
                    model
                        .save_gcrf(&output)
                        .map_err(|source| EngineError::Model {
                            kind,
                            path: output.clone(),
                            source,
                        })?;
                    Ok(ModelConversionStat {
                        kind,
                        input_bytes,
                        output_bytes: file_size(&output)?,
                    })
                })
                .collect::<Result<Vec<_>, EngineError>>()
        },
        || {
            let output = output_dir.join(LEXICON_FILE);
            Lexicon::load_from_grobid_home(grobid_home)?.save_glex(&output)?;
            file_size(&output)
        },
    );
    let models = models?;
    let lexicon_output_bytes = lexicon_bytes?;
    Ok(ConversionReport {
        total_input_bytes: models.iter().map(|stat| stat.input_bytes).sum(),
        total_output_bytes: lexicon_output_bytes
            + models.iter().map(|stat| stat.output_bytes).sum::<u64>(),
        models,
        lexicon_output_bytes,
    })
}

fn file_size(path: &Path) -> Result<u64, EngineError> {
    fs::metadata(path)
        .map(|meta| meta.len())
        .map_err(|source| EngineError::Io {
            path: path.to_owned(),
            source,
        })
}

fn load_model(kind: ModelKind, path: &Path) -> Result<CrfModel, EngineError> {
    CrfModel::load_gcrf(path).map_err(|source| EngineError::Model {
        kind,
        path: path.to_owned(),
        source,
    })
}

/// Immutable models and lexicon. Calls may share an engine across threads.
pub struct Engine {
    models: Vec<Option<CrfModel>>,
    lexicon: Lexicon,
    lexicon_loaded: bool,
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("models", &self.models.iter().flatten().count())
            .finish_non_exhaustive()
    }
}

struct OperationAssets {
    operation: Operation,
    required: &'static [ModelKind],
    optional: &'static [ModelKind],
}

use ModelKind::*;

const OPERATIONS: &[OperationAssets] = &[
    OperationAssets {
        operation: Operation::Inspect,
        required: &[],
        optional: &[],
    },
    OperationAssets {
        operation: Operation::Header,
        required: &[Segmentation, Header, NameHeader, AffiliationAddress, Date],
        optional: &[Citation, NameCitation],
    },
    OperationAssets {
        operation: Operation::Fulltext,
        required: &[
            Segmentation,
            Header,
            NameHeader,
            NameCitation,
            AffiliationAddress,
            Date,
            ReferenceSegmenter,
            Citation,
            Fulltext,
            Figure,
            Table,
        ],
        optional: &[],
    },
    OperationAssets {
        operation: Operation::References,
        required: &[
            Segmentation,
            ReferenceSegmenter,
            Citation,
            NameCitation,
            Date,
        ],
        optional: &[],
    },
    OperationAssets {
        operation: Operation::ParseCitation,
        required: &[Citation, NameCitation, Date],
        optional: &[],
    },
];

/// Reports compact-pack asset presence without loading any model.
pub fn capabilities(models_home: Option<&Path>) -> Capabilities {
    let present = |name: &str| models_home.is_some_and(|home| home.join(name).is_file());
    let pack_mode = if present(LEXICON_FILE)
        || ModelKind::ALL
            .iter()
            .any(|kind| models_home.is_some_and(|home| home.join(kind.compact_path()).is_file()))
    {
        PackMode::Compact
    } else if models_home.is_some_and(|home| {
        ModelKind::ALL
            .iter()
            .any(|kind| home.join(kind.wapiti_path()).is_file())
    }) {
        PackMode::RawGrobid
    } else {
        PackMode::Missing
    };
    let assets = |models: &[ModelKind]| {
        models
            .iter()
            .map(|kind| format!("{kind}.gcrf"))
            .collect::<Vec<_>>()
    };
    let operations = OPERATIONS
        .iter()
        .map(|entry| {
            let mut required_assets = assets(entry.required);
            if !entry.required.is_empty() {
                required_assets.insert(0, LEXICON_FILE.into());
            }
            let optional_assets = assets(entry.optional);
            let missing = |assets: &[String]| {
                assets
                    .iter()
                    .filter(|name| !present(name))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let missing_assets = missing(&required_assets);
            let missing_optional_assets = missing(&optional_assets);
            OperationCapability {
                operation: entry.operation,
                available: missing_assets.is_empty(),
                required_assets,
                optional_assets,
                missing_assets,
                missing_optional_assets,
            }
        })
        .collect();
    Capabilities {
        schema_version: SchemaVersion,
        version: env!("CARGO_PKG_VERSION").into(),
        models_home: models_home.map(Path::to_owned),
        pack_mode,
        operations,
    }
}

impl Engine {
    /// Opens a compact pack for full-document processing. Use setup to convert raw GROBID assets.
    pub fn load(assets_dir: &Path) -> Result<Self, EngineError> {
        Self::load_for_operation(assets_dir, Operation::Fulltext)
    }

    pub fn load_for_header(assets_dir: &Path) -> Result<Self, EngineError> {
        Self::load_for_operation(assets_dir, Operation::Header)
    }

    pub fn load_for_operation(
        assets_dir: &Path,
        operation: Operation,
    ) -> Result<Self, EngineError> {
        let entry = OPERATIONS
            .iter()
            .find(|entry| entry.operation == operation)
            .expect("every operation has an asset specification");
        if operation == Operation::Inspect {
            return Ok(Self {
                models: (0..ModelKind::ALL.len()).map(|_| None).collect(),
                lexicon: Lexicon::empty(),
                lexicon_loaded: false,
            });
        }
        Self::load_assets(assets_dir, entry.required, entry.optional)
    }

    pub fn load_for_model(assets_dir: &Path, kind: ModelKind) -> Result<Self, EngineError> {
        Self::load_assets(assets_dir, &[kind], &[])
    }

    fn load_assets(
        dir: &Path,
        required: &[ModelKind],
        optional: &[ModelKind],
    ) -> Result<Self, EngineError> {
        let (models, lexicon) = rayon::join(
            || {
                ModelKind::ALL
                    .par_iter()
                    .map(|&kind| {
                        let path = dir.join(kind.compact_path());
                        if required.contains(&kind) || (optional.contains(&kind) && path.is_file())
                        {
                            load_model(kind, &path).map(Some)
                        } else {
                            Ok(None)
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()
            },
            || Lexicon::load_glex(&dir.join(LEXICON_FILE)),
        );
        Ok(Self {
            models: models?,
            lexicon: lexicon?,
            lexicon_loaded: true,
        })
    }

    fn has_operation(&self, operation: Operation) -> bool {
        if operation == Operation::Inspect {
            return true;
        }
        let entry = OPERATIONS
            .iter()
            .find(|entry| entry.operation == operation)
            .expect("every operation has an asset specification");
        self.lexicon_loaded
            && entry
                .required
                .iter()
                .all(|&kind| self.models[kind as usize].is_some())
    }

    fn ensure_operation(&mut self, dir: &Path, operation: Operation) -> Result<(), EngineError> {
        if self.has_operation(operation) {
            return Ok(());
        }
        let entry = OPERATIONS
            .iter()
            .find(|entry| entry.operation == operation)
            .expect("every operation has an asset specification");
        let missing_models: Vec<ModelKind> = entry
            .required
            .iter()
            .copied()
            .chain(entry.optional.iter().copied().filter(|&kind| {
                self.models[kind as usize].is_none() && dir.join(kind.compact_path()).is_file()
            }))
            .filter(|&kind| self.models[kind as usize].is_none())
            .collect();
        let need_lexicon = !self.lexicon_loaded;
        let (loaded_models, loaded_lexicon) = rayon::join(
            || {
                missing_models
                    .par_iter()
                    .map(|&kind| {
                        load_model(kind, &dir.join(kind.compact_path())).map(|m| (kind, m))
                    })
                    .collect::<Result<Vec<_>, _>>()
            },
            || {
                if need_lexicon {
                    Lexicon::load_glex(&dir.join(LEXICON_FILE)).map(Some)
                } else {
                    Ok(None)
                }
            },
        );
        let loaded_models = loaded_models?;
        if let Some(lexicon) = loaded_lexicon? {
            self.lexicon = lexicon;
            self.lexicon_loaded = true;
        }
        for (kind, model) in loaded_models {
            self.models[kind as usize] = Some(model);
        }
        Ok(())
    }

    pub fn lexicon(&self) -> &Lexicon {
        &self.lexicon
    }

    pub fn model(&self, kind: ModelKind) -> Result<&CrfModel, EngineError> {
        self.model_if_loaded(kind)
            .ok_or(EngineError::MissingModel(kind))
    }

    pub(crate) fn model_if_loaded(&self, kind: ModelKind) -> Option<&CrfModel> {
        self.models[kind as usize].as_ref()
    }

    pub(crate) fn tag(
        &self,
        kind: ModelKind,
        features: &(impl Rows + ?Sized),
        scratch: &mut DecodeScratch,
    ) -> Result<Vec<&str>, EngineError> {
        let model = self.model(kind)?;
        let ids = model
            .tag_rows(features, scratch)
            .map_err(|source| EngineError::Decode { kind, source })?;
        Ok(ids.into_iter().map(|id| model.label_name(id)).collect())
    }
}

/// Persistent, lazily-loaded shared [`Engine`] for long-lived worker/serve processes.
///
/// Loads only the `.gcrf` models and `lexicon.glex` needed by the requested operations,
/// never reloading already-loaded assets, and allows concurrent readers with zero lock contention.
pub struct LazyEngine {
    assets_dir: PathBuf,
    inner: RwLock<Engine>,
}

impl LazyEngine {
    pub fn new(assets_dir: PathBuf) -> Self {
        Self {
            assets_dir,
            inner: RwLock::new(Engine {
                models: (0..ModelKind::ALL.len()).map(|_| None).collect(),
                lexicon: Lexicon::empty(),
                lexicon_loaded: false,
            }),
        }
    }

    pub fn with_operation<R>(
        &self,
        operation: Operation,
        f: impl FnOnce(&Engine) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        {
            let guard = self.inner.read().expect("LazyEngine lock poisoned");
            if guard.has_operation(operation) {
                return f(&guard);
            }
        }
        {
            let mut guard = self.inner.write().expect("LazyEngine lock poisoned");
            guard.ensure_operation(&self.assets_dir, operation)?;
        }
        let guard = self.inner.read().expect("LazyEngine lock poisoned");
        f(&guard)
    }
}

#[test]
fn reports_and_loads_only_citation_assets_for_parse_citation() {
    // All tokens get the same label, which exercises the date subcascade.
    const DATE_FIELD: &str = "#mdl#2#0\n#rdr#1/0/0\n6:u:test,\n#qrk#1\n6:<date>,\n#qrk#0\n";
    const YEAR_FIELD: &str = "#mdl#2#0\n#rdr#1/0/0\n6:u:test,\n#qrk#1\n6:<year>,\n#qrk#0\n";
    let home = std::env::temp_dir().join(format!("nosco-citation-pack-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let lexicon = Lexicon::empty();
    lexicon.save_glex(&home.join(LEXICON_FILE)).unwrap();
    for (kind, wapiti) in [
        (Citation, DATE_FIELD),
        (NameCitation, DATE_FIELD),
        (Date, YEAR_FIELD),
    ] {
        CrfModel::from_wapiti_reader(wapiti.as_bytes())
            .unwrap()
            .save_gcrf(home.join(kind.compact_path()))
            .unwrap();
    }
    let report = capabilities(Some(&home));
    let engine = Engine::load_for_operation(&home, Operation::ParseCitation);
    fs::remove_dir_all(&home).unwrap();
    assert_eq!(report.pack_mode, PackMode::Compact);
    assert_eq!(
        report
            .operations
            .iter()
            .filter(|op| op.available)
            .map(|op| op.operation)
            .collect::<Vec<_>>(),
        [Operation::Inspect, Operation::ParseCitation]
    );
    let engine = engine.unwrap();
    assert!(matches!(
        engine.model(Header),
        Err(EngineError::MissingModel(Header))
    ));
    assert_eq!(
        engine.parse_citation("2020").unwrap().date.unwrap().year,
        Some(2020)
    );
}

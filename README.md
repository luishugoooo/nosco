<img src="assets/icon.svg" width="48" height="48" alt="nosco">

# nosco

Nosco is a Rust engine for extracting scholarly documents and bibliographic metadata with [GROBID](https://github.com/grobidOrg/grobid) 0.9.1 CRF models. The entire pipeline runs in one process. Header-only mode loads only the models it needs.

## Usage

Download and unpack a [release binary and the GROBID 0.9.1 model pack](https://github.com/luishugoooo/nosco/releases/latest). Run the binary with `--models` pointing to the unpacked model directory.

To build from source and convert an upstream `grobid-home` into a compact model pack:

```bash
cargo build --release -p nosco-cli
./target/release/nosco setup --grobid-home /path/to/grobid-home --out ./assets
```

Process PDFs or raw bibliographic strings:

```bash
# Fulltext -> JSON or TEI P5 XML
./target/release/nosco process paper.pdf --models ./assets --format json --pretty
./target/release/nosco process paper.pdf --models ./assets --format tei --coords

# Directory batch / header-only
./target/release/nosco process ./pdfs/ --models ./assets --output ./out/ --jobs 4
./target/release/nosco process paper.pdf --models ./assets --mode header

# Raw parsers
./target/release/nosco parse-citation --models ./assets "A. Vaswani et al., Attention Is All You Need, NeurIPS, 2017."
./target/release/nosco parse-names --models ./assets "John A. Smith and Marie Curie"
./target/release/nosco parse-affiliation --models ./assets "Stanford University, Stanford, CA, USA"
./target/release/nosco parse-date --models ./assets "March 14, 2023"
```

As a Rust library:

```rust
use std::path::Path;
use nosco_engine::Engine;
use nosco_models::TeiOptions;

let engine = Engine::load(Path::new("./assets"))?;
let doc = engine.process_pdf_file(Path::new("paper.pdf"))?;
let json = doc.to_json_pretty()?;
let tei = doc.to_tei_xml(&TeiOptions::default())?;
```

## Benchmarks

### Extraction quality on 313 PDFs

Nosco v0.4.2 scored higher than GROBID on title similarity, author surname F1 and abstract token F1. Both systems used the GROBID 0.9.1 CRF models with consolidation disabled.

Nosco processed all 313 PDFs (6,999 pages) across 20 groups including arXiv, ACL Anthology, PMLR, eLife, Frontiers, MDPI and bioRxiv. We used these papers to tune extraction, so these results do not measure performance on unseen papers.

| Metric                      | Nosco v0.4.2 | GROBID 0.9.1 CRF |
| :-------------------------- | -----------: | ---------------: |
| Mean title similarity (312) |    **99.2%** |            96.9% |
| Missing titles              |        **0** |                5 |
| Author surname F1 (310)     |    **95.0%** |            91.1% |
| Abstract token F1 (277)     |    **94.5%** |            84.8% |
| Exact DOI matches           |      139/215 |          132/215 |
| References extracted (312)  |       17,632 |           18,115 |

Nosco v0.4.2 uses PDF text and page layout to distinguish running headers from titles, recover author names below the title and filter out affiliations, credentials and acknowledgements. It also removes manuscript line numbers, skips editorial boxes and recovers abstract text across layout breaks.

We excluded one mismatched metadata record and scored each field only where reference data was available. Title similarity takes the larger of normalized character sequence similarity and token F1. Author and abstract scores average per-paper multiset F1. Some preprint records list a later journal DOI. Reference counts measure volume only.

### Full-text performance on 313 PDFs

We benchmarked local release builds of Nosco v0.4.2 on the same corpus with four workers on a shared x86-64 Linux VM.

| CLI target           |        Runs | Wall time | Throughput (PDF/s) |  Peak RSS |
| :------------------- | ----------: | --------: | -----------------: | --------: |
| Linux musl (static)  |           1 |   37.78 s |               8.28 | 364.7 MiB |
| Linux glibc (native) | 3 (medians) |   30.89 s |              10.13 | 405.5 MiB |

To measure full-text throughput on your own PDFs, run the following command.

```bash
nosco bench ./pdfs --models ./assets --mode fulltext --jobs 4
```

#### Linux allocator experiment

On Linux musl, switching only the allocator to mimalloc gave a **2.37× speedup**. Median wall time fell from 17.01 s to 7.17 s and median peak RSS rose from 162 to 262 MiB. We ran each configuration three times with four workers on the same 40 PDFs (945 pages, two papers per group).

The Nosco v0.4.2 CLI uses mimalloc only on Linux musl. The glibc timings overlapped, so glibc retains its system allocator. Applications using the Rust library choose their own allocator.

## Why It's Fast

- **Single-process pipeline** — PDF parsing, layout analysis, feature extraction, and CRF decoding run in memory without spawning `pdfalto`, writing intermediate XML to disk, or crossing JVM/JNI boundaries.
- **Compacted binary models & lexicons** — `nosco setup` strips L1-zeroed observations from upstream Wapiti text models (182.2 MiB → 2.99 MiB `.gcrf`) and packs lexicons into a flat-arena `.glex` binary trie, avoiding startup decompression and text parsing.
- **Flat memory layout & scratch reuse** — tokens, trie nodes, and CRF weights live in contiguous arrays without per-object JVM/GC overhead, and workers reuse a single `DecodeScratch` buffer across sequences and documents.
- **No raster image decoding** — `nosco-pdf` keeps image bounding boxes for layout and figure detection and discards raw image stream bytes immediately.
- **Shared read-only weights** — immutable models and lexicons are shared (`Send + Sync`) across Rayon threads for both multi-PDF batches and parallel citation parsing.

## Crates

- `nosco-crf` — Wapiti-compatible linear-chain CRF decoder and `.gcrf` binary format
- `nosco-lexicon` — tokenizer, prefix trie matcher, and `.glex` binary cache
- `nosco-pdf` — PDF content interpreter (`lopdf`), CMap/font decoding, XY-cut layout (`#![forbid(unsafe_code)]`)
- `nosco-features` — feature extractors for all 11 GROBID CRF models
- `nosco-models` — document structs and JSON / TEI P5 XML serializers
- `nosco-engine` — fulltext cascade, raw string parsers, callout and affiliation linking
- `nosco-cli` — `nosco` CLI (`setup`, `process`, `parse-*`, `eval`, `bench`)

## Limitations

Born-digital PDFs only (no OCR), CRF models only (no DeLFT/GPU models), and local CLI/library only (no HTTP server or external Crossref consolidation).

## License

[Apache-2.0](LICENSE). See [NOTICE](NOTICE) for upstream GROBID/Wapiti and bundled font/glyph table attributions. `nosco` is an independent project and is not affiliated with or endorsed by the GROBID project.

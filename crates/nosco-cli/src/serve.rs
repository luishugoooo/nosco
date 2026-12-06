use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use nosco_engine::{EngineError, LazyEngine, Operation, capabilities, inspect_pdf_file};
use nosco_pdf::ExtractOptions;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
struct ServeRequest {
    id: Value,
    op: String,
    #[serde(default)]
    input: Option<PathBuf>,
    #[serde(default)]
    max_pages: Option<u64>,
    #[serde(default)]
    output: Option<PathBuf>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    models: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct ServeResponse {
    id: Value,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl ServeResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            category: None,
            error: None,
        }
    }

    fn err(id: Value, category: &'static str, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            category: Some(category),
            error: Some(error.into()),
        }
    }
}

pub fn run_serve(models: Option<PathBuf>, jobs: Option<usize>) -> Result<()> {
    let models_dir = models.or_else(|| std::env::var_os("NOSCO_MODELS").map(PathBuf::from));
    let engine = models_dir.clone().map(|dir| Arc::new(LazyEngine::new(dir)));
    let stdout = Arc::new(Mutex::new(BufWriter::new(io::stdout())));
    let mut pool_builder = rayon::ThreadPoolBuilder::new();
    if let Some(n) = jobs {
        pool_builder = pool_builder.num_threads(n.max(1));
    }
    let pool = pool_builder.build()?;

    let stdin = io::stdin();
    let reader = stdin.lock();
    run_serve_loop(reader, stdout, models_dir, engine, &pool)
}

fn run_serve_loop<R: BufRead, W: Write + Send>(
    reader: R,
    writer: Arc<Mutex<BufWriter<W>>>,
    models_dir: Option<PathBuf>,
    engine: Option<Arc<LazyEngine>>,
    pool: &rayon::ThreadPool,
) -> Result<()> {
    pool.in_place_scope(|scope| {
        for line in reader.lines() {
            let line = match line {
                Ok(line) => line,
                Err(_) => break,
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: ServeRequest = match serde_json::from_str(trimmed) {
                Ok(req) => req,
                Err(err) => {
                    let _ = write_response(
                        &writer,
                        &ServeResponse::err(
                            Value::Null,
                            "invalid-request",
                            format!("invalid JSON request: {err}"),
                        ),
                    );
                    continue;
                }
            };
            if req.op == "shutdown" {
                let _ = write_response(
                    &writer,
                    &ServeResponse::ok(req.id, json!({ "shutdown": true })),
                );
                break;
            }
            let writer = Arc::clone(&writer);
            let models_dir = models_dir.clone();
            let engine = engine.clone();
            scope.spawn(move |_| {
                let resp = handle_request(req, models_dir.as_deref(), engine.as_deref());
                let _ = write_response(&writer, &resp);
            });
        }
    });
    Ok(())
}

fn write_response<W: Write>(writer: &Mutex<BufWriter<W>>, resp: &ServeResponse) -> io::Result<()> {
    let mut guard = writer.lock().expect("serve writer lock poisoned");
    serde_json::to_writer(&mut *guard, resp).map_err(io::Error::other)?;
    guard.write_all(b"\n")?;
    guard.flush()
}

fn classify_engine_error(err: &EngineError) -> &'static str {
    match err {
        EngineError::MissingModel(_) => "models-missing",
        EngineError::Io { .. } => "io-error",
        EngineError::Model { .. } | EngineError::Lexicon(_) => "models-missing",
        EngineError::Pdf(_) | EngineError::Decode { .. } => "parse-failed",
    }
}

fn write_output_file(path: &Path, json_str: &str) -> Result<(), (&'static str, String)> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| ("io-error", format!("creating {}: {e}", parent.display())))?;
    }
    fs::write(path, json_str)
        .map_err(|e| ("io-error", format!("writing {}: {e}", path.display())))?;
    Ok(())
}

fn handle_request(
    req: ServeRequest,
    default_models: Option<&Path>,
    engine: Option<&LazyEngine>,
) -> ServeResponse {
    let id = req.id;
    match req.op.as_str() {
        "capabilities" => {
            let dir = req.models.as_deref().or(default_models);
            match serde_json::to_value(capabilities(dir)) {
                Ok(val) => ServeResponse::ok(id, val),
                Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
            }
        }
        "inspect" => {
            let Some(input) = req.input else {
                return ServeResponse::err(id, "invalid-request", "missing `input` field");
            };
            let max_pages = req
                .max_pages
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(nosco_engine::HEADER_SAMPLE_PAGES);
            let options = ExtractOptions {
                max_pages: Some(max_pages.max(1)),
            };
            match inspect_pdf_file(&input, options) {
                Ok(result) => match serde_json::to_value(&result) {
                    Ok(val) => ServeResponse::ok(id, val),
                    Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                },
                Err(err) => ServeResponse::err(id, classify_engine_error(&err), err.to_string()),
            }
        }
        "header" => {
            let Some(input) = req.input else {
                return ServeResponse::err(id, "invalid-request", "missing `input` field");
            };
            let Some(engine) = engine else {
                return ServeResponse::err(id, "models-missing", "no models directory configured");
            };
            match engine.with_operation(Operation::Header, |e| e.process_header_file(&input)) {
                Ok(header) => match serde_json::to_value(&header) {
                    Ok(val) => ServeResponse::ok(id, val),
                    Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                },
                Err(err) => ServeResponse::err(id, classify_engine_error(&err), err.to_string()),
            }
        }
        "fulltext" => {
            let Some(input) = req.input else {
                return ServeResponse::err(id, "invalid-request", "missing `input` field");
            };
            let Some(engine) = engine else {
                return ServeResponse::err(id, "models-missing", "no models directory configured");
            };
            match engine.with_operation(Operation::Fulltext, |e| e.process_pdf_file(&input)) {
                Ok(doc) => {
                    if let Some(output_path) = req.output {
                        match doc.to_json() {
                            Ok(rendered) => match write_output_file(&output_path, &rendered) {
                                Ok(()) => ServeResponse::ok(
                                    id,
                                    json!({ "output": output_path.to_string_lossy() }),
                                ),
                                Err((cat, msg)) => ServeResponse::err(id, cat, msg),
                            },
                            Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                        }
                    } else {
                        match serde_json::to_value(&doc) {
                            Ok(val) => ServeResponse::ok(id, val),
                            Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                        }
                    }
                }
                Err(err) => ServeResponse::err(id, classify_engine_error(&err), err.to_string()),
            }
        }
        "references" => {
            let Some(input) = req.input else {
                return ServeResponse::err(id, "invalid-request", "missing `input` field");
            };
            let Some(engine) = engine else {
                return ServeResponse::err(id, "models-missing", "no models directory configured");
            };
            match engine
                .with_operation(Operation::References, |e| e.process_references_file(&input))
            {
                Ok(refs) => match serde_json::to_value(&refs) {
                    Ok(val) => ServeResponse::ok(id, val),
                    Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                },
                Err(err) => ServeResponse::err(id, classify_engine_error(&err), err.to_string()),
            }
        }
        "parse-citation" => {
            let Some(text) = req.text else {
                return ServeResponse::err(id, "invalid-request", "missing `text` field");
            };
            let Some(engine) = engine else {
                return ServeResponse::err(id, "models-missing", "no models directory configured");
            };
            match engine.with_operation(Operation::ParseCitation, |e| e.parse_citation(&text)) {
                Ok(bib) => match serde_json::to_value(&bib) {
                    Ok(val) => ServeResponse::ok(id, val),
                    Err(err) => ServeResponse::err(id, "parse-failed", err.to_string()),
                },
                Err(err) => ServeResponse::err(id, classify_engine_error(&err), err.to_string()),
            }
        }
        other => ServeResponse::err(id, "invalid-request", format!("unknown op: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn serve_handles_capabilities_invalid_and_shutdown() {
        let requests = concat!(
            "{\"id\":1,\"op\":\"capabilities\"}\n",
            "{\"id\":2,\"op\":\"unknown\"}\n",
            "{\"id\":3,\"op\":\"inspect\"}\n",
            "{\"id\":4,\"op\":\"shutdown\"}\n",
        );
        let output = Arc::new(Mutex::new(BufWriter::new(Vec::<u8>::new())));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        run_serve_loop(
            Cursor::new(requests.as_bytes()),
            Arc::clone(&output),
            None,
            None,
            &pool,
        )
        .unwrap();
        let bytes = output.lock().unwrap().get_ref().clone();
        let text = String::from_utf8(bytes).unwrap();
        let mut responses: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        responses.sort_by_key(|v| v["id"].as_u64().unwrap_or(0));
        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["ok"], true);
        assert_eq!(responses[0]["result"]["schema_version"], 2);
        assert_eq!(responses[1]["ok"], false);
        assert_eq!(responses[1]["category"], "invalid-request");
        assert_eq!(responses[2]["ok"], false);
        assert_eq!(responses[2]["category"], "invalid-request");
        assert_eq!(responses[3]["ok"], true);
        assert_eq!(responses[3]["result"]["shutdown"], true);
    }
}

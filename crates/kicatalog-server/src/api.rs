use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kicatalog_core::ops::{self, Ctx, OpOutcome};
use kicatalog_core::parts::{self, PartInput};
use kicatalog_core::preview::repo_symbol_chain;
use kicatalog_core::stock::StockItem;
use kicatalog_core::{Error, Kind, footprint, fsutil, kicad_http, symbol};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::telemetry::KicadRequest;

type St = State<Arc<AppState>>;

pub fn router(state: Arc<AppState>, ui_dir: Option<PathBuf>) -> Router {
    let api = Router::new()
        .route("/api/status", get(status))
        .route("/api/index", get(index))
        .route("/api/rescan", post(rescan))
        .route("/api/ops", post(run_op))
        .route("/api/stock/{kind}", get(stock_search))
        .route("/api/stock/{kind}/{lib}/{name}", get(stock_item))
        .route("/api/preview/{source}/{kind}/{lib}/{name}", get(preview))
        .route("/api/parts/preview", post(part_preview))
        .route("/api/kicad/httplib", get(httplib_file))
        .route("/api/kicad/setup", get(kicad_setup_check).post(kicad_setup_apply))
        .route("/api/kicad/connection", get(kicad_connection))
        .route("/api/projects", get(projects_list).post(projects_add))
        .route("/api/projects/remove", post(projects_remove))
        .route("/api/lint", post(lint))
        .route("/api/relink", post(relink))
        .route("/api/usage", get(usage))
        // KiCad HTTP library API (never answers list requests with an error).
        .route("/kicad/v1", get(kicad_root))
        .route("/kicad/v1/", get(kicad_root))
        .route("/kicad/v1/categories.json", get(kicad_categories))
        .route("/kicad/v1/parts/category/{file}", get(kicad_category))
        .route("/kicad/v1/parts/{file}", get(kicad_part))
        .with_state(state);
    match ui_dir {
        Some(dir) => {
            let index = dir.join("index.html");
            api.fallback_service(
                tower_http::services::ServeDir::new(dir).fallback(tower_http::services::ServeFile::new(index)),
            )
        }
        None => api,
    }
}

// ---------------------------------------------------------------- errors

pub struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = match &self.0 {
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Invalid(_) | Error::Parse { .. } => StatusCode::BAD_REQUEST,
            Error::Io { .. } | Error::Tool(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (code, Json(json!({ "error": self.0.to_string() }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

/// Run blocking core work off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> kicatalog_core::Result<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError(Error::Tool(format!("worker failed: {e}"))))?
        .map_err(ApiError)
}

// ---------------------------------------------------------------- status and index

async fn status(State(s): St) -> ApiResult<Json<Value>> {
    let st = s.clone();
    let git = blocking(move || st.git.status()).await?;
    let idx = s.index();
    Ok(Json(json!({
        "library": s.repo.root(),
        "kicad": s.install,
        "preview_available": s.previewer.is_some(),
        "git": git,
        "counts": {
            "symbols": idx.symbols.len(),
            "footprints": idx.footprints.len(),
            "libraries": idx.libraries.len(),
            "problems": idx.problems.len(),
        },
    })))
}

async fn index(State(s): St) -> Response {
    Json(&*s.index()).into_response()
}

async fn rescan(State(s): St) -> ApiResult<Json<Value>> {
    let idx = blocking(move || s.rebuild_index()).await?;
    Ok(Json(json!({ "symbols": idx.symbols.len(), "footprints": idx.footprints.len() })))
}

// ---------------------------------------------------------------- operations

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum OpRequest {
    CreateLibrary {
        kind: Kind,
        name: String,
    },
    RenameLibrary {
        kind: Kind,
        old: String,
        new: String,
    },
    DeleteLibrary {
        kind: Kind,
        name: String,
    },
    CopyItem {
        kind: Kind,
        lib: String,
        name: String,
        dst_lib: String,
        new_name: Option<String>,
    },
    RenameItem {
        kind: Kind,
        lib: String,
        old: String,
        new: String,
    },
    MoveItem {
        kind: Kind,
        lib: String,
        name: String,
        dst_lib: String,
    },
    DeleteItem {
        kind: Kind,
        lib: String,
        name: String,
    },
    AssignUids {
        kind: Option<Kind>,
        lib: Option<String>,
    },
    RegenerateUid {
        kind: Kind,
        lib: String,
        name: String,
    },
    SyncTables,
    ConvertToSymdir {
        lib: String,
    },
    ImportSymbol {
        lib: String,
        name: String,
        dst_lib: String,
    },
    ImportFootprint {
        lib: String,
        name: String,
        dst_lib: String,
        #[serde(default = "yes")]
        copy_models: bool,
    },
    CopyModels {
        lib: String,
        name: String,
    },
    /// Bind 3D models to their footprints (one footprint with lib and name, else all).
    BindModels {
        lib: Option<String>,
        name: Option<String>,
    },
    /// Import several stock items into one library, as one commit.
    ImportItems {
        kind: Kind,
        items: Vec<ops::StockRef>,
        dst_lib: String,
        #[serde(default = "yes")]
        copy_models: bool,
    },
    NormalizeSymbolNames,
    SavePart {
        part: PartInput,
    },
    DeletePart {
        id: String,
    },
    InitRegistry,
}

fn yes() -> bool {
    true
}

#[derive(Serialize)]
struct OpResponse {
    message: String,
    warnings: Vec<String>,
    commit: Option<String>,
}

async fn run_op(State(s): St, Json(req): Json<OpRequest>) -> ApiResult<Json<OpResponse>> {
    let _guard = s.op_lock.lock().await;
    let st = s.clone();
    let resp = blocking(move || {
        let s = st;
        let use_git = s.git.is_repo();
        // Outside changes (edits made in KiCad) are captured but not committed, unless the
        // operation changes the same files (see Git::commit_operation).
        let before = if use_git {
            s.git.ensure_editable()?;
            s.git.outside_changes()?
        } else {
            Vec::new()
        };
        // Start from the files as they are now (KiCad may have changed them).
        let index = s.rebuild_index()?;
        let cx = Ctx { repo: &s.repo, index: &index, kicad_cli: s.install.kicad_cli.as_deref() };
        let out: OpOutcome = match req {
            OpRequest::CreateLibrary { kind, name } => ops::create_library(&cx, kind, &name),
            OpRequest::RenameLibrary { kind, old, new } => ops::rename_library(&cx, kind, &old, &new),
            OpRequest::DeleteLibrary { kind, name } => ops::delete_library(&cx, kind, &name),
            OpRequest::CopyItem { kind, lib, name, dst_lib, new_name } => {
                ops::copy_item(&cx, kind, &lib, &name, &dst_lib, new_name.as_deref().filter(|n| !n.is_empty()))
            }
            OpRequest::RenameItem { kind, lib, old, new } => ops::rename_item(&cx, kind, &lib, &old, &new),
            OpRequest::MoveItem { kind, lib, name, dst_lib } => ops::move_item(&cx, kind, &lib, &name, &dst_lib),
            OpRequest::DeleteItem { kind, lib, name } => ops::delete_item(&cx, kind, &lib, &name),
            OpRequest::AssignUids { kind, lib } => ops::assign_uids(&cx, kind.zip(lib.as_deref())),
            OpRequest::RegenerateUid { kind, lib, name } => ops::regenerate_uid(&cx, kind, &lib, &name),
            OpRequest::SyncTables => ops::sync_tables(&cx),
            OpRequest::ConvertToSymdir { lib } => ops::convert_to_symdir(&cx, &lib),
            OpRequest::ImportSymbol { lib, name, dst_lib } => ops::import_symbol(&cx, &s.stock, &lib, &name, &dst_lib),
            OpRequest::ImportFootprint { lib, name, dst_lib, copy_models } => {
                ops::import_footprint(&cx, &s.stock, &lib, &name, &dst_lib, copy_models)
            }
            OpRequest::CopyModels { lib, name } => ops::bind_models(&cx, &s.stock, Some((&lib, &name))),
            OpRequest::BindModels { lib, name } => {
                ops::bind_models(&cx, &s.stock, lib.as_deref().zip(name.as_deref()))
            }
            OpRequest::ImportItems { kind, items, dst_lib, copy_models } => {
                ops::import_batch(&cx, &s.stock, kind, &items, &dst_lib, copy_models)
            }
            OpRequest::NormalizeSymbolNames => ops::normalize_symbol_names(&cx),
            OpRequest::SavePart { part } => ops::save_part(&cx, &part),
            OpRequest::DeletePart { id } => ops::delete_part(&cx, &id),
            OpRequest::InitRegistry => ops::init_registry(&cx),
        }?;
        s.rebuild_index()?;
        let mut warnings = out.warnings.clone();
        let commit = if use_git {
            let c = s.git.commit_operation(&out.touched, &out.commit_message(), &before)?;
            if let Some((id, paths)) = &c.recorded {
                warnings.push(format!(
                    "This operation changed {} file(s) that also had changes made outside KiCatalog;                      those changes were committed first, on their own (commit {id})",
                    paths.len()
                ));
            }
            c.commit
        } else {
            None
        };
        Ok(OpResponse { message: out.message, warnings, commit })
    })
    .await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------- stock libraries

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

fn parse_kind(k: &str) -> ApiResult<Kind> {
    match k {
        "symbol" => Ok(Kind::Symbol),
        "footprint" => Ok(Kind::Footprint),
        _ => Err(ApiError(Error::Invalid(format!("unknown kind {k}")))),
    }
}

async fn stock_search(State(s): St, Path(kind): Path<String>, Query(q): Query<SearchQuery>) -> ApiResult<Json<Value>> {
    let kind = parse_kind(&kind)?;
    let cached = s.stock_catalog.read().expect("stock lock").get(&kind).cloned();
    let catalog = match cached {
        Some(c) => c,
        None => {
            let st = s.clone();
            let items = Arc::new(blocking(move || st.stock.catalog(kind)).await?);
            s.stock_catalog.write().expect("stock lock").insert(kind, items.clone());
            items
        }
    };
    let terms: Vec<String> = q.q.to_lowercase().split_whitespace().map(String::from).collect();
    let limit = q.limit.unwrap_or(300).min(2000);
    let matches: Vec<&StockItem> = catalog
        .iter()
        .filter(|i| {
            let hay = format!("{}:{}", i.lib, i.name).to_lowercase();
            terms.iter().all(|t| hay.contains(t.as_str()))
        })
        .collect();
    Ok(Json(json!({ "total": matches.len(), "items": &matches[..matches.len().min(limit)] })))
}

async fn stock_item(State(s): St, Path((kind, lib, name)): Path<(String, String, String)>) -> ApiResult<Json<Value>> {
    let kind = parse_kind(&kind)?;
    let v = blocking(move || -> kicatalog_core::Result<Value> {
        Ok(match kind {
            Kind::Symbol => {
                let chain = s.stock.symbol_files(&lib, &name)?;
                let mut info = symbol::info(symbol::single(&chain[0].1)?);
                if let Some((_, root)) = chain.last().filter(|_| chain.len() > 1) {
                    let base = symbol::info(symbol::single(root)?);
                    info.pin_count = base.pin_count;
                    info.unit_count = base.unit_count;
                }
                json!({ "lib": lib, "info": info })
            }
            Kind::Footprint => {
                let doc = fsutil::read_doc(&s.stock.footprint_path(&lib, &name)?)?;
                json!({ "lib": lib, "info": footprint::info(&doc) })
            }
        })
    })
    .await?;
    Ok(Json(v))
}

// ---------------------------------------------------------------- previews

#[derive(Deserialize)]
struct PreviewQuery {
    unit: Option<usize>,
}

async fn preview(
    State(s): St,
    Path((source, kind, lib, name)): Path<(String, String, String, String)>,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<Response> {
    let kind = parse_kind(&kind)?;
    let stock = match source.as_str() {
        "repo" => false,
        "stock" => true,
        _ => return Err(ApiError(Error::Invalid(format!("unknown source {source}")))),
    };
    let (svg, units) = blocking(move || -> kicatalog_core::Result<(String, usize)> {
        let pv =
            s.previewer.as_ref().ok_or_else(|| Error::Tool("previews need kicad-cli, which was not found".into()))?;
        let files = match kind {
            Kind::Symbol => {
                let chain = if stock {
                    s.stock.symbol_files(&lib, &name)?
                } else {
                    repo_symbol_chain(&s.repo, &s.index(), &lib, &name)?
                };
                pv.symbol(&name, &chain)?
            }
            Kind::Footprint => {
                let path = if stock {
                    s.stock.footprint_path(&lib, &name)?
                } else {
                    let idx = s.index();
                    let fp =
                        idx.footprint(&lib, &name).ok_or_else(|| Error::NotFound(format!("footprint {lib}:{name}")))?;
                    s.repo.root().join(&fp.path)
                };
                vec![pv.footprint(&name, &fsutil::read_doc(&path)?)?]
            }
        };
        let unit = q.unit.unwrap_or(1).clamp(1, files.len());
        Ok((fsutil::read(&files[unit - 1])?, files.len()))
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/svg+xml".to_string()),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::HeaderName::from_static("x-unit-count"), units.to_string()),
        ],
        svg,
    )
        .into_response())
}

// ---------------------------------------------------------------- parts

/// Live feedback for the part editor: issues, generated text and the exact KiCad record.
async fn part_preview(State(s): St, Json(input): Json<PartInput>) -> Json<Value> {
    let idx = s.index();
    let entry = parts::evaluate(&idx, &input);
    let record = kicad_http::part_record(&idx, &entry);
    Json(json!({
        "issues": entry.issues,
        "generated": entry.generated,
        "symbol_ref": entry.symbol_ref,
        "footprint_ref": entry.footprint_ref,
        "record": record,
    }))
}

async fn httplib_file(State(s): St) -> Response {
    let body = serde_json::to_string_pretty(&kicad_http::httplib_file(s.port)).unwrap_or_default();
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"kicatalog.kicad_httplib\""),
        ],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------- KiCad HTTP library

// Every list endpoint answers 200, serving the last good response if building a new one
// fails: KiCad 10.0.8 can crash on an error answer to its background poll.

/// Record one KiCad request (see `telemetry`).
fn record(s: &AppState, headers: &HeaderMap, path: &str, body: &Value, fallback: bool, categories: bool) {
    let header = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let token_ok = header(header::AUTHORIZATION) == format!("Token {}", kicad_http::TOKEN);
    let req = KicadRequest {
        at: crate::telemetry::now(),
        path: path.to_string(),
        user_agent: header(header::USER_AGENT),
        token_ok,
        items: body.as_array().map(|a| a.len()),
        fallback,
    };
    s.telemetry.record(req, categories.then_some(body));
}

async fn kicad_root(State(s): St, headers: HeaderMap) -> Json<Value> {
    let v = kicad_http::root();
    record(&s, &headers, "", &v, false, false);
    Json(v)
}

async fn kicad_categories(State(s): St, headers: HeaderMap) -> Json<Value> {
    let (v, fallback) = s.telemetry.respond("categories", json!([]), || kicad_http::categories(&s.index()));
    record(&s, &headers, "categories.json", &v, fallback, true);
    Json(v)
}

async fn kicad_category(State(s): St, headers: HeaderMap, Path(file): Path<String>) -> Json<Value> {
    let id = file.strip_suffix(".json").unwrap_or(&file);
    let (v, fallback) =
        s.telemetry.respond(&format!("category/{id}"), json!([]), || kicad_http::category_parts(&s.index(), id));
    record(&s, &headers, &format!("parts/category/{file}"), &v, fallback, false);
    Json(v)
}

/// KiCad never calls this while category lists carry full records (Milestone 0), so an
/// unknown part may still be a 404.
async fn kicad_part(State(s): St, headers: HeaderMap, Path(file): Path<String>) -> Response {
    let id = file.strip_suffix(".json").unwrap_or(&file);
    let found = kicad_http::part(&s.index(), id);
    record(&s, &headers, &format!("parts/{file}"), found.as_ref().unwrap_or(&Value::Null), false, false);
    match found {
        Some(v) => Json(v).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown part" }))).into_response(),
    }
}

/// Is KiCad connected, and is it up to date? (Plain-language state plus the request log.)
async fn kicad_connection(State(s): St) -> ApiResult<Json<Value>> {
    let running = blocking(|| Ok(kicatalog_core::kicad_config::running_kicad())).await?;
    let current = kicad_http::categories(&s.index());
    Ok(Json(json!(s.telemetry.report(&current, running, kicad_http::POLL_SECONDS))))
}

// ---------------------------------------------------------------- KiCad setup (Milestone 3)

async fn kicad_setup_check(State(s): St) -> ApiResult<Json<Value>> {
    let report = blocking(move || s.kicad_setup().check()).await?;
    Ok(Json(json!(report)))
}

async fn kicad_setup_apply(State(s): St) -> ApiResult<Json<Value>> {
    let _guard = s.op_lock.lock().await;
    let st = s.clone();
    let (changes, report) = blocking(move || {
        let setup = st.kicad_setup();
        let changes = setup.apply(&crate::settings::backup_dir("kicad-config"))?;
        Ok((changes, setup.check()?))
    })
    .await?;
    Ok(Json(json!({ "changes": changes, "report": report })))
}

// ---------------------------------------------------------------- projects and schematic checks

#[derive(Deserialize)]
struct ProjectBody {
    project: PathBuf,
}

fn project_list(s: &AppState) -> Value {
    let st = s.settings.read().expect("settings lock");
    Value::Array(
        st.projects
            .iter()
            .map(|p| {
                let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                json!({ "path": p, "name": name, "exists": p.exists() })
            })
            .collect(),
    )
}

async fn projects_list(State(s): St) -> Json<Value> {
    Json(project_list(&s))
}

async fn projects_add(State(s): St, Json(b): Json<ProjectBody>) -> ApiResult<Json<Value>> {
    let dir = kicatalog_core::schematic::project_dir(&b.project)?;
    let has_kicad = fsutil::list_dir(&dir)?.iter().any(|p| {
        let n = fsutil::file_name(p);
        n.ends_with(".kicad_pro") || n.ends_with(".kicad_sch")
    });
    if !has_kicad {
        return Err(ApiError(Error::Invalid(format!("{} contains no KiCad project or schematic", dir.display()))));
    }
    {
        let mut st = s.settings.write().expect("settings lock");
        if !st.projects.iter().any(|p| p == &b.project) {
            st.projects.push(b.project.clone());
            st.save()
                .map_err(|e| ApiError(Error::Io { path: crate::Settings::path().unwrap_or_default(), source: e }))?;
        }
    }
    Ok(Json(project_list(&s)))
}

async fn projects_remove(State(s): St, Json(b): Json<ProjectBody>) -> ApiResult<Json<Value>> {
    {
        let mut st = s.settings.write().expect("settings lock");
        st.projects.retain(|p| p != &b.project);
        st.save().map_err(|e| ApiError(Error::Io { path: crate::Settings::path().unwrap_or_default(), source: e }))?;
    }
    Ok(Json(project_list(&s)))
}

async fn lint(State(s): St, Json(b): Json<ProjectBody>) -> ApiResult<Json<Value>> {
    let report =
        blocking(move || kicatalog_core::schematic::lint_project(&s.index(), &s.http_nickname(), &b.project)).await?;
    Ok(Json(json!(report)))
}

async fn relink(State(s): St, Json(b): Json<ProjectBody>) -> ApiResult<Json<Value>> {
    let _guard = s.op_lock.lock().await;
    let st = s.clone();
    let changes = blocking(move || {
        kicatalog_core::schematic::relink_project(
            &st.index(),
            &st.http_nickname(),
            &b.project,
            &crate::settings::backup_dir("schematics"),
        )
    })
    .await?;
    Ok(Json(json!({ "changes": changes })))
}

/// Which known projects use each part: part id -> [{project, references}].
async fn usage(State(s): St) -> ApiResult<Json<Value>> {
    let map = blocking(move || {
        let projects = s.settings.read().expect("settings lock").projects.clone();
        let idx = s.index();
        let nick = s.http_nickname();
        let mut out: std::collections::BTreeMap<String, Vec<Value>> = std::collections::BTreeMap::new();
        for p in projects {
            let Ok(report) = kicatalog_core::schematic::lint_project(&idx, &nick, &p) else { continue };
            let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for (id, refs) in report.parts_used {
                out.entry(id).or_default().push(json!({ "project": name, "path": p, "references": refs }));
            }
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!(map)))
}

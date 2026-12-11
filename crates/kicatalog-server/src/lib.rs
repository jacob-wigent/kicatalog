//! Localhost HTTP API. The GUI (browser tab or desktop shell) is a client of this API, and
//! in Milestone 2 the same server will answer KiCad's HTTP library requests.

mod api;
pub mod settings;
pub mod telemetry;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use kicatalog_core::git::Git;
use kicatalog_core::kicad::KicadInstall;
use kicatalog_core::kicad_config::{self, DEFAULT_HTTP_NICKNAME, KicadSetup};
use kicatalog_core::preview::Previewer;
use kicatalog_core::stock::{Stock, StockItem};
use kicatalog_core::{Index, Kind, LibraryRepo};

pub use settings::Settings;

pub const DEFAULT_PORT: u16 = 7766;

pub struct AppState {
    pub repo: LibraryRepo,
    pub install: KicadInstall,
    pub stock: Stock,
    pub previewer: Option<Previewer>,
    pub git: Git,
    pub index: RwLock<Arc<Index>>,
    pub stock_catalog: RwLock<HashMap<Kind, Arc<Vec<StockItem>>>>,
    /// Serialises operations: one file change + commit at a time.
    pub op_lock: tokio::sync::Mutex<()>,
    /// Port the server listens on (written into the .kicad_httplib file).
    pub port: u16,
    pub settings: RwLock<Settings>,
    /// KiCad requests and the last good KiCad responses.
    pub telemetry: telemetry::Telemetry,
}

impl AppState {
    pub fn new(library: PathBuf, settings: &Settings, port: u16) -> kicatalog_core::Result<AppState> {
        let repo = LibraryRepo::open(library)?;
        let install = KicadInstall::detect(&settings.kicad);
        let stock = Stock::from_install(&install);
        let previewer = Previewer::new(&install, Previewer::default_cache_dir()).ok();
        let index = Index::build(&repo, stock.model_dir.as_deref())?;
        Ok(AppState {
            git: Git::new(repo.root()),
            repo,
            install,
            stock,
            previewer,
            index: RwLock::new(Arc::new(index)),
            stock_catalog: RwLock::new(HashMap::new()),
            op_lock: tokio::sync::Mutex::new(()),
            port,
            settings: RwLock::new(settings.clone()),
            telemetry: telemetry::Telemetry::default(),
        })
    }

    pub fn http_nickname(&self) -> String {
        self.settings
            .read()
            .expect("settings lock")
            .http_nickname
            .clone()
            .unwrap_or_else(|| DEFAULT_HTTP_NICKNAME.to_string())
    }

    pub fn kicad_setup(&self) -> KicadSetup {
        let st = self.settings.read().expect("settings lock");
        KicadSetup {
            config_dir: st.kicad_config_dir.clone().or_else(kicad_config::default_config_dir),
            repo_root: self.repo.root().to_path_buf(),
            httplib_path: settings::app_config_dir().join("kicatalog.kicad_httplib"),
            port: self.port,
            http_nickname: self.http_nickname(),
            skip_running_check: false,
        }
    }

    /// The current index. A panic elsewhere never makes this unavailable (a poisoned lock is
    /// still read), because the KiCad endpoints must keep answering.
    pub fn index(&self) -> Arc<Index> {
        self.index.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn rebuild_index(&self) -> kicatalog_core::Result<Arc<Index>> {
        let idx = Arc::new(Index::build(&self.repo, self.stock.model_dir.as_deref())?);
        *self.index.write().unwrap_or_else(|e| e.into_inner()) = idx.clone();
        Ok(idx)
    }
}

/// Serve the API (and the built UI from `ui_dir`, if given) on 127.0.0.1:`port`.
pub async fn serve(state: Arc<AppState>, port: u16, ui_dir: Option<PathBuf>) -> std::io::Result<()> {
    let app = api::router(state, ui_dir);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("KiCatalog listening on http://{addr}");
    axum::serve(listener, app).await
}

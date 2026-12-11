//! `kicatalog`: headless entry point (also the development server for the web UI).

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use kicatalog_core::git::Git;
use kicatalog_core::{Index, KicadInstall, LibraryRepo};
use kicatalog_server::{AppState, DEFAULT_PORT, Settings};

#[derive(Parser)]
#[command(name = "kicatalog", version, about = "KiCad library manager (headless)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the API on 127.0.0.1 (and the built web UI, if --ui is given).
    Serve {
        /// Library repo folder. Remembered in the settings file for next time.
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        port: Option<u16>,
        /// Folder with the built web UI (ui/dist).
        #[arg(long)]
        ui: Option<PathBuf>,
    },
    /// Create the library repo skeleton (folders and empty library tables).
    Init {
        path: PathBuf,
        /// Also run `git init` and make a first commit.
        #[arg(long)]
        git: bool,
    },
    /// Index a library repo and print its health report.
    Check {
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// Show what KiCad installation was detected.
    Kicad,
    /// Check a KiCad project's schematics against the library.
    Lint {
        /// Project folder, .kicad_pro or .kicad_sch
        project: PathBuf,
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// Check (and with --apply, fix) KiCad's configuration for KiCatalog.
    KicadSetup {
        #[arg(long)]
        apply: bool,
        #[arg(long)]
        library: Option<PathBuf>,
        #[arg(long)]
        port: Option<u16>,
    },
}

fn library_or_settings(arg: Option<PathBuf>, settings: &Settings) -> anyhow::Result<PathBuf> {
    arg.or_else(|| settings.library.clone())
        .context("no library repo given; pass --library <folder> (it is remembered afterwards)")
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    let mut settings = Settings::load();
    match cli.cmd {
        Cmd::Serve { library, port, ui } => {
            let library = library_or_settings(library, &settings)?;
            let port = port.or(settings.port).unwrap_or(DEFAULT_PORT);
            let state = Arc::new(AppState::new(library.clone(), &settings, port)?);
            // Remember the resolved absolute path, so it works from any working directory.
            let library = state.repo.root().to_path_buf();
            if settings.library.as_ref() != Some(&library) {
                settings.library = Some(library);
                settings.save().ok();
            }
            if state.previewer.is_none() {
                eprintln!("warning: kicad-cli not found; previews are disabled");
            }
            let idx = state.index();
            eprintln!(
                "library {}: {} symbols, {} footprints, {} problems",
                state.repo.root().display(),
                idx.symbols.len(),
                idx.footprints.len(),
                idx.problems.len()
            );
            tokio::runtime::Runtime::new()?.block_on(kicatalog_server::serve(state, port, ui))?;
        }
        Cmd::Init { path, git } => {
            let repo = LibraryRepo::init(&path)?;
            if git {
                let g = Git::new(repo.root());
                if !g.is_repo() {
                    g.init()?;
                }
                let paths: Vec<PathBuf> =
                    kicatalog_core::git::LIBRARY_PATHS.iter().map(|p| repo.root().join(p)).collect();
                g.commit_paths(&paths, "Create KiCatalog library")?;
            }
            println!("initialised {}", repo.root().display());
        }
        Cmd::Check { library } => {
            let library = library_or_settings(library, &settings)?;
            let repo = LibraryRepo::open(library)?;
            let install = KicadInstall::detect(&settings.kicad);
            let idx = Index::build(&repo, install.model_dir.as_deref())?;
            println!(
                "{} libraries, {} symbols, {} footprints",
                idx.libraries.len(),
                idx.symbols.len(),
                idx.footprints.len()
            );
            for p in &idx.problems {
                println!("{:?}\t{}\t{}", p.severity, p.code, p.message);
            }
            if idx.problems.iter().any(|p| p.severity == kicatalog_core::index::Severity::Error) {
                bail!("library has errors");
            }
        }
        Cmd::Lint { project, library } => {
            let library = library_or_settings(library, &settings)?;
            let state = AppState::new(library, &settings, settings.port.unwrap_or(DEFAULT_PORT))?;
            let report = kicatalog_core::schematic::lint_project(&state.index(), &state.http_nickname(), &project)?;
            for f in &report.findings {
                println!("{:?}	{}	{}	{}", f.severity, f.file, f.reference, f.message);
            }
            println!("{} schematic file(s); {:?}", report.files.len(), report.counts);
            if report.findings.iter().any(|f| f.severity == kicatalog_core::index::Severity::Error) {
                bail!("schematic check found errors");
            }
        }
        Cmd::KicadSetup { apply, library, port } => {
            let library = library_or_settings(library, &settings)?;
            let port = port.or(settings.port).unwrap_or(DEFAULT_PORT);
            let state = AppState::new(library, &settings, port)?;
            let setup = state.kicad_setup();
            if apply {
                for c in setup.apply(&kicatalog_server::settings::backup_dir("kicad-config"))? {
                    println!("changed: {c}");
                }
            }
            println!("{}", serde_json::to_string_pretty(&setup.check()?)?);
        }
        Cmd::Kicad => {
            println!("{}", serde_json::to_string_pretty(&KicadInstall::detect(&settings.kicad))?);
        }
    }
    Ok(())
}

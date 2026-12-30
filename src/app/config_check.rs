//! `git paw config check`: validates a config without running anything.

use serde::Serialize;

use crate::app::Env;
use crate::config::REPO_FILE;
use crate::config::check::{Finding, Level};
use crate::config::load::{LoadFrom, Source, load};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;

#[derive(Serialize)]
struct Doc<'a> {
    ok: bool,
    files: &'a [Source],
    findings: Vec<LayerFinding<'a>>,
    values: Vec<Value>,
    error: Option<String>,
}

#[derive(Serialize)]
struct LayerFinding<'a> {
    file: &'a str,
    #[serde(flatten)]
    finding: &'a Finding,
}

#[derive(Serialize)]
struct Value {
    key: String,
    from: String,
}

/// Runs `config check`.
pub fn run(env: &Env, strict: bool, file: Option<&str>, out: &mut Output) -> Result<Exit> {
    let main = &env.main;
    let here = env.here()?.map_or_else(|| main.clone(), |w| w.path);
    let working = file.map_or_else(|| here.join(REPO_FILE), |f| env.cwd.join(f));
    if file.is_some() && !env.files.exists(&working) {
        return Err(PawError::refused(format!(
            "{} does not exist",
            working.display()
        )));
    }
    let mut from = LoadFrom::standard(main, &env.home, &env.places);
    from.working_file = Some(working);
    let loaded = load(&*env.git, &from)?;
    report(&loaded, strict, out)
}

fn report(loaded: &crate::config::load::Loaded, strict: bool, out: &mut Output) -> Result<Exit> {
    for s in &loaded.sources {
        let state = match (&s.skipped, s.exists) {
            (Some(_), _) => "skipped".to_string(),
            (None, true) => format!(
                "version {}",
                s.version.map_or("?".into(), |v| v.to_string())
            ),
            (None, false) => "not found".to_string(),
        };
        out.line(&format!("{:<10} {} ({state})", s.layer, s.location));
    }
    for n in &loaded.notes {
        out.line(&format!("note: {n}"));
    }
    let mut warnings = 0;
    for (layer, f) in &loaded.findings {
        let tag = match f.level {
            Level::Error => "error",
            Level::Warning => {
                warnings += 1;
                "warning"
            }
            Level::Note => "note",
        };
        out.line(&format!("{tag}: [{layer}] {}", f.message));
    }
    if let Some(e) = &loaded.blocking {
        out.line(&format!("error: {e}"));
    }
    if !out.json() && loaded.blocking.is_none() {
        let c = &loaded.config;
        out.line(&format!("mode: {:?}, remote: {}", c.land.mode, c.land.remote).to_lowercase());
        for (k, from) in &loaded.provenance {
            out.line(&format!("  {k} <- {from}"));
        }
    }
    let ok = loaded.blocking.is_none() && !(strict && warnings > 0);
    out.doc(&Doc {
        ok,
        files: &loaded.sources,
        findings: loaded
            .findings
            .iter()
            .map(|(l, f)| LayerFinding {
                file: l,
                finding: f,
            })
            .collect(),
        values: loaded
            .provenance
            .iter()
            .map(|(k, v)| Value {
                key: k.clone(),
                from: v.clone(),
            })
            .collect(),
        error: loaded.blocking.as_ref().map(ToString::to_string),
    });
    if let Some(e) = &loaded.blocking {
        return Err(PawError::failed(e.to_string()));
    }
    if strict && warnings > 0 {
        return Err(PawError::failed(format!(
            "{warnings} warning(s), and --strict fails on any"
        )));
    }
    Ok(Exit::Done)
}

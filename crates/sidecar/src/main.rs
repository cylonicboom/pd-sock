//! sidecar: one of these runs next to each pd dedicated server.
//!
//! pd reads at a seam of files on disk and one local UDP channel. This
//! program fills that seam from the outside: it turns servers.json into
//! the standing file, turns the diary into status.json, (when asked)
//! answers join events with verdicts, and (when configured) writes which
//! build pd runs to the operator's repo. pd never speaks HTTP and never
//! parses a DID; everything that does lives here.

mod config;
mod directory;
mod record;
mod status;
mod verdict;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use sockcore::diary::Tailer;
use sockcore::intercom::{ApiInfo, Intercom};
use sockcore::principal::Principal;
use sockcore::ticket::keys;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

use config::{Config, Overrides, Verify};
use status::StatusState;

#[derive(Debug, Parser)]
#[command(
    name = "sidecar",
    version,
    about = "fills the seam next to one pd dedicated server"
)]
struct Cli {
    /// Path to sidecar.toml.
    #[arg(
        long,
        env = "SIDECAR_CONFIG",
        default_value = "./sidecar.toml",
        global = true
    )]
    config: PathBuf,
    #[command(flatten)]
    overrides: Overrides,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Run the loops until SIGINT/SIGTERM (the default).
    Run,
    /// Fetch servers.json once and report what would be written and
    /// whether pd's intercom answers. Exits 0 unless the config is bad.
    Check,
}

type SharedStatus = Arc<Mutex<StatusState>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let cfg = Config::load(&cli.config, &cli.overrides)?;
    match cli.cmd.unwrap_or(Cmd::Run) {
        Cmd::Run => run(cfg).await,
        Cmd::Check => check(cfg).await,
    }
}

/// Load api.json and bind a socket at pd. Any failure means "no intercom".
pub async fn connect_intercom(api_json: &Path) -> anyhow::Result<Intercom> {
    let info =
        ApiInfo::load(api_json).with_context(|| format!("reading {}", api_json.display()))?;
    Intercom::connect(&info)
        .await
        .context("binding the intercom socket")
}

async fn run(cfg: Config) -> anyhow::Result<()> {
    tracing::info!(
        instance = %cfg.instance,
        servers = %cfg.servers_url,
        verify = %cfg.verify,
        "sidecar starting"
    );

    let intercom_present = match &cfg.api_json {
        Some(p) => match connect_intercom(p).await {
            Ok(_) => {
                tracing::info!(
                    "intercom: {} readable, nudges and verdicts enabled",
                    p.display()
                );
                true
            }
            Err(e) => {
                tracing::warn!("intercom: absent ({e:#}); running on files alone");
                false
            }
        },
        None => {
            tracing::info!("intercom: no api_json configured; running on files alone");
            false
        }
    };

    let auth_key = match (cfg.verify, &cfg.auth_pubkey) {
        (Verify::Required, Some(p)) => Some(
            keys::load_verifying(p)
                .with_context(|| format!("loading auth public key {}", p.display()))?,
        ),
        _ => None,
    };

    let (stop_tx, stop_rx) = watch::channel(false);
    let status: SharedStatus = Arc::new(Mutex::new(StatusState::new(cfg.instance.clone())));
    let cfg = Arc::new(cfg);

    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(directory_loop(
        cfg.clone(),
        status.clone(),
        stop_rx.clone(),
    )));
    tasks.push(tokio::spawn(diary_loop(
        cfg.clone(),
        status.clone(),
        stop_rx.clone(),
    )));
    match (auth_key, &cfg.api_json) {
        (Some(key), Some(api_json)) if intercom_present => {
            tasks.push(tokio::spawn(verdict::run(
                api_json.clone(),
                key,
                cfg.revoked_file.clone(),
                stop_rx.clone(),
            )));
        }
        (Some(key), Some(api_json)) => {
            // keep trying: pd may simply not be up yet
            tracing::warn!(
                "verify = required but the intercom is down; verdicts start when it answers"
            );
            tasks.push(tokio::spawn(verdict::run(
                api_json.clone(),
                key,
                cfg.revoked_file.clone(),
                stop_rx.clone(),
            )));
        }
        (Some(_), None) => {
            tracing::warn!(
                "verify = required but no api_json configured; no verdicts will be given"
            );
        }
        (None, _) => {}
    }
    // config refuses a writer without api_json, so both are here or neither
    if let (Some(writer), Some(api_json)) = (&cfg.record, &cfg.api_json) {
        tasks.push(tokio::spawn(record::run(
            writer.clone(),
            cfg.instance.clone(),
            api_json.clone(),
            stop_rx.clone(),
        )));
    }

    wait_for_signal().await;
    tracing::info!("shutting down");
    let _ = stop_tx.send(true);
    for t in tasks {
        let _ = t.await;
    }
    Ok(())
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("cannot listen for SIGTERM: {e}");
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Write status.json if anything changed. Errors are logged, not fatal:
/// a status file nobody can write must not stop the standing file.
fn flush_status(status: &SharedStatus, path: &Path) {
    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
    match s.write_if_changed(path) {
        Ok(true) => tracing::debug!("status: wrote {}", path.display()),
        Ok(false) => {}
        Err(e) => tracing::warn!("status: cannot write {}: {e}", path.display()),
    }
}

/// Every poll: fetch servers.json, derive the standing file, write it if
/// it changed, nudge pd. On a fetch failure the file is left as it was
/// and the next try waits longer.
async fn directory_loop(cfg: Arc<Config>, status: SharedStatus, mut stop: watch::Receiver<bool>) {
    let client = match directory::http_client() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("directory: cannot build an HTTP client: {e}");
            return;
        }
    };
    let poll = Duration::from_secs(cfg.poll_secs);
    let mut failures: u32 = 0;
    let mut last_dropped: Vec<Principal> = Vec::new();
    let mut warned_missing = false;

    loop {
        match directory::fetch(&client, &cfg.servers_url).await {
            Ok(file) => {
                if failures > 0 {
                    tracing::info!(
                        "directory: servers.json is back after {failures} failed fetches"
                    );
                }
                failures = 0;
                match directory::derive(&file, &cfg.instance) {
                    None => {
                        if !warned_missing {
                            tracing::warn!(
                                "directory: no entry named {:?} in servers.json; leaving {} alone",
                                cfg.instance,
                                cfg.standing_file.display()
                            );
                            warned_missing = true;
                        }
                    }
                    Some(d) => {
                        warned_missing = false;
                        if d.dropped != last_dropped {
                            if d.dropped.is_empty() {
                                tracing::info!("directory: dropped uuid: entries are gone from our standing list");
                            } else {
                                let list: Vec<String> =
                                    d.dropped.iter().map(ToString::to_string).collect();
                                tracing::warn!(
                                    "directory: dropping {} uuid: entries from standing (never a credential): {}",
                                    list.len(),
                                    list.join(" ")
                                );
                            }
                            last_dropped = d.dropped.clone();
                        }
                        apply_standing(&cfg, &d.standing).await;
                        status
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_standing(d.standing);
                        flush_status(&status, &cfg.status_file);
                    }
                }
            }
            Err(e) => {
                failures = failures.saturating_add(1);
                let wait = directory::backoff(poll, failures);
                tracing::warn!(
                    "directory: cannot fetch servers.json ({e:#}); keeping {} as it is, retry in {}s",
                    cfg.standing_file.display(),
                    wait.as_secs()
                );
            }
        }
        let wait = directory::backoff(poll, failures);
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// Write the standing file if it changed, then tell pd. The nudge opens a
/// fresh socket each time so a restarted pd (new port, new token) is found
/// without the sidecar restarting.
async fn apply_standing(cfg: &Config, standing: &[Principal]) {
    match sockcore::standing::write_if_changed(&cfg.standing_file, standing) {
        Ok(false) => {}
        Ok(true) => {
            tracing::info!(
                "directory: wrote {} ({} standing)",
                cfg.standing_file.display(),
                standing.iter().filter(|p| p.allowed_standing()).count()
            );
            let Some(api_json) = &cfg.api_json else {
                return;
            };
            match connect_intercom(api_json).await {
                Ok(ic) => match ic.exec("captain standing reload", None).await {
                    Ok(r) => tracing::info!("intercom: captain standing reload -> {}", r.text),
                    Err(e) => tracing::warn!("intercom: captain standing reload failed ({e}); pd will pick up the mtime change"),
                },
                Err(e) => tracing::debug!("intercom: not nudging ({e:#}); pd will pick up the mtime change"),
            }
        }
        Err(e) => tracing::error!(
            "directory: cannot write {}: {e}",
            cfg.standing_file.display()
        ),
    }
}

/// Once a second: new CAPTAIN lines into the status state, then flush.
async fn diary_loop(cfg: Arc<Config>, status: SharedStatus, mut stop: watch::Receiver<bool>) {
    let mut tailer = Tailer::new(&cfg.log_dir, true);
    tracing::info!("diary: tailing {}", tailer.path().display());
    let mut warned = false;
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        match tailer.poll_captain() {
            Ok(lines) => {
                warned = false;
                for line in lines {
                    let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                    if s.apply_captain(&line) {
                        let now = s.status();
                        tracing::info!(
                            verb = %line.verb,
                            "diary: chair is now uuid={:?} name={:?} account={:?}",
                            now.captain_uuid,
                            now.captain_name,
                            now.captain
                        );
                    }
                }
                flush_status(&status, &cfg.status_file);
            }
            Err(e) => {
                if !warned {
                    tracing::warn!("diary: cannot read {}: {e}", tailer.path().display());
                    warned = true;
                }
            }
        }
    }
}

/// `sidecar check`: a dry run of the directory step plus an intercom ping.
async fn check(cfg: Config) -> anyhow::Result<()> {
    println!("instance:      {}", cfg.instance);
    println!("servers.json:  {}", cfg.servers_url);
    println!("standing file: {}", cfg.standing_file.display());
    println!("status file:   {}", cfg.status_file.display());
    println!("log dir:       {}", cfg.log_dir.display());
    println!("verify:        {}", cfg.verify);

    match directory::http_client() {
        Err(e) => println!("fetch:         FAILED to build HTTP client: {e:#}"),
        Ok(client) => match directory::fetch(&client, &cfg.servers_url).await {
            Err(e) => {
                println!("fetch:         FAILED ({e:#}); the standing file would be left as it is")
            }
            Ok(file) => {
                println!(
                    "fetch:         ok, {} server(s), schema v{}",
                    file.servers.len(),
                    file.version
                );
                match directory::derive(&file, &cfg.instance) {
                    None => println!(
                        "entry:         NOT FOUND; the standing file would be left as it is"
                    ),
                    Some(d) => {
                        if !d.dropped.is_empty() {
                            let list: Vec<String> =
                                d.dropped.iter().map(ToString::to_string).collect();
                            println!("dropped:       {}", list.join(" "));
                        }
                        let rendered = sockcore::standing::render(&d.standing);
                        let current = std::fs::read_to_string(&cfg.standing_file).ok();
                        let state = match &current {
                            Some(c) if *c == rendered => "unchanged",
                            Some(_) => "WOULD CHANGE",
                            None => "WOULD BE CREATED",
                        };
                        println!("standing:      {} entries ({state})", d.standing.len());
                        println!("--- standing file would contain ---");
                        print!("{rendered}");
                        println!("--- end ---");
                    }
                }
            }
        },
    }

    match &cfg.api_json {
        None => println!("intercom:      no api_json configured"),
        Some(p) => match ApiInfo::load(p) {
            Err(e) => println!("intercom:      no api.json ({e})"),
            Ok(info) => match Intercom::connect(&info).await {
                Err(e) => println!("intercom:      cannot bind ({e})"),
                Ok(mut ic) => {
                    ic.timeout = Duration::from_millis(500);
                    ic.retries = 1;
                    match ic.exec("ping", None).await {
                        Ok(r) => println!(
                            "intercom:      ok (pid {}, proto {}, reply {:?})",
                            info.pid, info.proto, r.text
                        ),
                        Err(sockcore::intercom::IntercomError::NoReply(_)) => {
                            println!("intercom:      no reply from port {}", info.port)
                        }
                        Err(e) => println!("intercom:      error: {e}"),
                    }
                }
            },
        },
    }

    match (&cfg.verify, &cfg.auth_pubkey) {
        (_, Some(p)) => match keys::load_verifying(p) {
            Ok(_) => println!("auth pubkey:   ok ({})", p.display()),
            Err(e) => println!("auth pubkey:   UNREADABLE ({e:#})"),
        },
        (Verify::Off, None) => println!("auth pubkey:   not configured (verify is off)"),
        (Verify::Required, None) => println!("auth pubkey:   MISSING but verify is required"),
    }

    // the build record: what would be written, never written from here
    match (&cfg.record, &cfg.api_json) {
        (None, _) => {
            println!("build record:  not configured (pds_url, record_handle, record_password_file)")
        }
        (Some(_), None) => println!("build record:  configured but no api_json"),
        (Some(w), Some(p)) => {
            println!(
                "build record:  {}/{} on {} as {}",
                record::COLLECTION,
                cfg.instance,
                w.pds_url,
                w.handle
            );
            match std::fs::metadata(&w.password_file) {
                Ok(_) => println!("app password:  {} (present)", w.password_file.display()),
                Err(e) => println!(
                    "app password:  UNREADABLE {} ({e})",
                    w.password_file.display()
                ),
            }
            match ApiInfo::load(p) {
                Err(e) => println!("build record:  nothing yet, no api.json ({e})"),
                Ok(info) => {
                    let (rec, dropped) = record::BuildRecord::from_api(&info);
                    for d in &dropped {
                        println!("dropped:       {d}");
                    }
                    if rec.is_empty() {
                        println!("build record:  pd says no build; nothing would be written");
                    } else {
                        println!("--- build record would be ---");
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&rec.to_value(chrono::Utc::now()))
                                .unwrap_or_default()
                        );
                        println!("--- end ---");
                    }
                }
            }
        }
    }
    Ok(())
}

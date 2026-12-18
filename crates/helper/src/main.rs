//! fojo-helper: the small player-side binary shipped with the game.
//!
//! It signs the player in through the system browser and leaves what pd
//! needs at the seam, as files in a config dir and strings for CLI args.
//! A sign-in leaves two things: a ten-minute ticket, and (when auth issues
//! them) a pass good for weeks, bound to a device key made here that never
//! leaves this machine. pd proves it holds that key at every join, so the
//! player signs in about once a month instead of before every session.
//! pd never speaks HTTP; this does, on the player's behalf, and only when
//! online features are used.
//!
//! On a player's own host that requires sign-in, pd also starts `verify`:
//! it answers that host's joins the way a dedicated server's sidecar does.
//!
//! `builds` keeps every fojo build this machine has, side by side.

mod builds;
mod callback;
mod code;
mod store;
#[cfg(unix)]
mod verify;
mod window;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use clap::{Parser, Subcommand};
use sockcore::servers::ServersFile;
use tokio::net::TcpListener;

use store::{SavedPass, SavedTicket, Store};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Parser, Debug)]
#[command(
    name = "fojo-helper",
    version,
    about = "signs in and leaves pd its ticket, its pass and servers.json"
)]
struct Cli {
    /// Directory for ticket.json, pass.json and servers.json. Defaults to the per-user
    /// config dir for institute.baeddel.fojo.
    #[arg(long, global = true, env = "FOJO_DATA_DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Sign in through the browser; save the ticket and the pass.
    Login {
        /// Base URL of the fojo auth service. Remembered after a sign-in,
        /// so it is only needed the first time.
        #[arg(long)]
        auth: Option<String>,
        /// Your handle (e.g. someone.bsky.social). Remembered likewise.
        /// Not needed with --code: you type it where you sign in.
        #[arg(long)]
        handle: Option<String>,
        /// Print the login URL instead of opening a browser.
        #[arg(long)]
        no_browser: bool,
        /// Sign in by code: this prints a short code and an address, and
        /// you sign in on any browser - your phone. For a machine where a
        /// browser is awkward (a Steam Deck), and what the game uses.
        #[arg(long)]
        code: bool,
        /// With --code: write progress to this file (default: signin.json
        /// beside the ticket). The game reads it.
        #[arg(long)]
        status_file: Option<PathBuf>,
        /// With --code: a label echoed into the status file, so its reader
        /// can tell this sign-in's file from the last one's.
        #[arg(long)]
        run: Option<String>,
    },
    /// Print the saved ticket.
    Ticket {
        /// Print the path of the ticket file instead.
        #[arg(long)]
        path: bool,
    },
    /// Show the saved pass: who, until when, and this machine's device
    /// key (the public half - what an operator needs to revoke it).
    Pass {
        /// Print the path of the pass file instead.
        #[arg(long)]
        path: bool,
    },
    /// Remove the saved ticket, the pass and this machine's device key.
    Logout,
    /// Fetch servers.json, check it, and write it where the game reads it.
    Servers {
        /// URL of the operator's servers.json.
        #[arg(long)]
        url: String,
        /// Where to write it. Defaults to servers.json next to the ticket.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Answer a hosting game's joins: check each player's ticket or pass
    /// the way a server's sidecar does, over pd's intercom. pd starts this
    /// itself for a host that requires sign-in; runs until SIGTERM.
    Verify {
        /// pd's api.json (port, token) for the intercom.
        #[arg(long)]
        api: PathBuf,
        /// Base URL of the fojo auth service whose key the passes must
        /// carry. Default: the one the last sign-in used.
        #[arg(long)]
        auth: Option<String>,
    },
    /// The build store: fojo builds kept side by side in the data dir.
    #[command(subcommand)]
    Builds(builds::Cmd),
    /// Open the launcher window: play, servers, host, sign in, builds.
    Window,
}

fn main() {
    if let Err(e) = start() {
        eprintln!("fojo-helper: {e:#}");
        std::process::exit(1);
    }
}

fn start() -> Result<()> {
    let cli = Cli::parse();
    // verify runs unattended with its stderr in a log file: say what it does
    let quiet = if matches!(cli.cmd, Cmd::Verify { .. }) {
        "info"
    } else {
        "warn"
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| quiet.into()),
        )
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr)
        .init();
    let dir = match cli.data_dir {
        Some(ref d) => d.clone(),
        None => store::default_dir()?,
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    match cli.cmd {
        // the window's event loop must have the main thread (macOS insists);
        // the async work runs on the runtime's threads beside it
        Cmd::Window => window::run(dir, rt),
        cmd => rt.block_on(run(dir, cmd)),
    }
}

async fn run(dir: PathBuf, cmd: Cmd) -> Result<()> {
    let store = Store::new(dir.clone());
    match cmd {
        Cmd::Login {
            auth,
            handle,
            no_browser,
            code,
            status_file,
            run,
        } => {
            // what the last sign-in used, so neither has to be said twice
            let known = store.load_account();
            let auth = auth.or(known.auth);
            if code {
                let path = status_file.unwrap_or_else(|| code::default_status_path(&store));
                let report = code::Reporter::new(Some(path), run);
                let result = match &auth {
                    Some(auth) => code::login(&store, auth, &report).await,
                    None => Err(anyhow!(
                        "no sign-in address yet: run `fojo-helper login --code --auth <url>` once"
                    )),
                };
                match &result {
                    Ok(()) => store.save_account(&store::Account {
                        auth,
                        handle: known.handle,
                    }),
                    // whoever is reading the status file gets the reason too
                    Err(e) => report.state("failed", &format!("{e:#}")),
                }
                result
            } else {
                let auth = auth.ok_or_else(|| anyhow!("--auth <url> is needed the first time"))?;
                let handle = handle
                    .or(known.handle)
                    .ok_or_else(|| anyhow!("--handle <you> is needed the first time"))?;
                login(&store, &auth, &handle, no_browser).await?;
                store.save_account(&store::Account {
                    auth: Some(auth),
                    handle: Some(handle),
                });
                Ok(())
            }
        }
        Cmd::Ticket { path } => ticket(&store, path),
        Cmd::Pass { path } => pass(&store, path),
        Cmd::Logout => {
            let had_ticket = store.remove_ticket()?;
            let had_pass = store.remove_pass()?;
            if had_ticket {
                println!("signed out; removed {}", store.ticket_path().display());
            }
            if had_pass {
                println!(
                    "removed {} and the device key in it; the next sign-in makes a new key",
                    store.pass_path().display()
                );
            }
            if !had_ticket && !had_pass {
                println!("not signed in (no {})", store.ticket_path().display());
            }
            Ok(())
        }
        Cmd::Builds(cmd) => builds::run(&dir, cmd).await,
        Cmd::Servers { url, out } => servers(&store, &url, out).await,
        #[cfg(unix)]
        Cmd::Verify { api, auth } => verify::verify(&store, api, auth).await,
        #[cfg(not(unix))]
        Cmd::Verify { .. } => Err(anyhow!("verify is POSIX only so far")),
        Cmd::Window => unreachable!("start() opens the window itself"),
    }
}

fn random_state() -> String {
    let mut b = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    B64.encode(b)
}

/// Minimal query-string escaping for the handle: enough for the characters
/// a handle or DID can carry.
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn login(store: &Store, auth: &str, handle: &str, no_browser: bool) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("binding a loopback port")?;
    let port = listener.local_addr()?.port();
    let state = random_state();
    // the device key: only its public half goes in the URL
    let device = store.device_key();
    let url = format!(
        "{}/login?handle={}&port={port}&state={state}&key={}",
        auth.trim_end_matches('/'),
        url_encode(handle),
        sockcore::pass::key_text(&device.verifying_key())
    );

    if no_browser {
        println!("open this in a browser on this machine:\n  {url}");
    } else {
        eprintln!("opening your browser to sign in as {handle}…");
        if let Err(e) = open::that_detached(&url) {
            eprintln!("could not open a browser ({e}); open this yourself:\n  {url}");
        }
    }
    eprintln!(
        "waiting up to {} minutes for the sign-in to come back on 127.0.0.1:{port}",
        LOGIN_TIMEOUT.as_secs() / 60
    );

    let cb = callback::wait_for_ticket(listener, &state, LOGIN_TIMEOUT).await?;
    let saved = SavedTicket::from_ticket(&cb.ticket, Some(handle.to_string()))
        .context("auth sent back something that is not a ticket")?;
    store.save_ticket(&saved)?;
    println!(
        "signed in as {} ({}, unverified); ticket expires {}\nsaved to {}",
        saved.handle.as_deref().unwrap_or("?"),
        saved.did,
        saved.exp.to_rfc3339(),
        store.ticket_path().display()
    );
    match cb.pass {
        Some(p) => match SavedPass::new(&p, &device, &saved.did, Some(handle.to_string())) {
            Ok(sp) => {
                store.save_pass(&sp)?;
                println!(
                    "pass good until {}; the game signs in with it by itself until then\nsaved to {} (holds this machine's key: keep it private)",
                    sp.exp.to_rfc3339(),
                    store.pass_path().display()
                );
            }
            // the ticket is still good; say why there is no pass and carry on
            Err(e) => eprintln!("auth sent a pass this helper will not keep: {e}"),
        },
        None => eprintln!(
            "this auth issued no pass; the ticket above is all there is, and it lasts minutes"
        ),
    }
    Ok(())
}

fn pass(store: &Store, path_only: bool) -> Result<()> {
    if path_only {
        println!("{}", store.pass_path().display());
        return Ok(());
    }
    let Some(p) = store.load_pass()? else {
        return Err(anyhow!("no pass; run `fojo-helper login` first"));
    };
    let decoded = sockcore::pass::Pass::decode_unverified(&sockcore::Wire::FOJO, &p.pass)
        .map_err(|e| anyhow!("{e}"))?;
    let status = if chrono::Utc::now() > decoded.exp {
        "EXPIRED - sign in again"
    } else {
        "valid"
    };
    // never the pass file's `key`: that is the private half
    println!(
        "did:        {}  (unverified: decoded without checking the signature)\nhandle:     {}\nexp:        {}  ({status})\ndevice key: {}  (public; an operator revokes this sign-in by this)",
        decoded.did,
        decoded.handle.or(p.handle.clone()).unwrap_or_else(|| "-".into()),
        decoded.exp.to_rfc3339(),
        p.public_key_text()?,
    );
    Ok(())
}

fn ticket(store: &Store, path_only: bool) -> Result<()> {
    if path_only {
        println!("{}", store.ticket_path().display());
        return Ok(());
    }
    let Some(t) = store.load_ticket()? else {
        return Err(anyhow!("not signed in; run `fojo-helper login` first"));
    };
    // Re-decode so what we print is what the string says, not what we
    // remembered at save time.
    let decoded = store::decode_unverified(&t.ticket)?;
    let now = chrono::Utc::now();
    let status = if now > decoded.exp {
        "EXPIRED"
    } else {
        "valid"
    };
    println!("{}", t.ticket);
    eprintln!(
        "did:    {}  (unverified: decoded without checking the signature)\nhandle: {}\nexp:    {}  ({status})",
        decoded.did,
        decoded.handle.or(t.handle).unwrap_or_else(|| "-".into()),
        decoded.exp.to_rfc3339(),
    );
    Ok(())
}

async fn servers(store: &Store, url: &str, out: Option<PathBuf>) -> Result<()> {
    let out = out.unwrap_or_else(|| store.servers_path());
    let client = sockcore::http::with_env_ca_bundle(
        reqwest::Client::builder()
            .user_agent(concat!("fojo-helper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30)),
    )?
    .build()?;
    let body = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?
        .error_for_status()
        .with_context(|| format!("fetching {url}"))?
        .text()
        .await?;
    let file = ServersFile::parse(&body).with_context(|| format!("{url} is not a servers.json"))?;
    store::write_atomic(&out, body.as_bytes(), false)?;
    print!("{}", servers_table(&file));
    eprintln!("{} server(s); wrote {}", file.servers.len(), out.display());
    Ok(())
}

/// One line per server: name host:port proto captain.
fn servers_table(f: &ServersFile) -> String {
    let mut s = String::new();
    for e in &f.servers {
        let captain = e
            .captain
            .as_deref()
            .or(e.captain_name.as_deref())
            .unwrap_or("-");
        s.push_str(&format!(
            "{}\t{}:{}\t{}\t{}\n",
            e.name, e.host, e.port, e.proto, captain
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_and_encoding() {
        let f = ServersFile::parse(
            r#"{"servers":[{"name":"baeddel","host":"h","proto":93,"captain":"did:plc:x"},{"name":"b","host":"i","captain_name":"Joanna"}]}"#,
        )
        .unwrap();
        assert_eq!(
            servers_table(&f),
            "baeddel\th:27100\t93\tdid:plc:x\nb\ti:27100\t0\tJoanna\n"
        );
        assert_eq!(url_encode("some.one@x y"), "some.one%40x%20y");
        assert_eq!(random_state().len(), 22);
    }
}

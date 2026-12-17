//! `auth`: the one fojo service that talks to an identity provider.
//!
//! Identity is atproto (Bluesky) only. A player's browser lands on
//! `/login`, goes through their PDS's OAuth flow, and comes back to
//! `/callback` with a DID. auth signs a short-lived `sockcore::ticket`
//! for that DID and hands it to the helper on the player's machine. Game
//! servers verify tickets offline against `/pubkey`; nothing on a game box
//! ever talks to a PDS.

mod config;
mod device;
mod oauth;
mod server;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use config::Config;
use ed25519_dalek::SigningKey;
use sockcore::ticket::keys;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "auth",
    about = "fojo sign-in: atproto OAuth in, signed tickets out"
)]
struct Cli {
    /// Config file (TOML). Missing file means defaults + env.
    #[arg(long, default_value = "auth.toml", global = true)]
    config: PathBuf,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the HTTP service (the default).
    Serve,
    /// Write a fresh signing key to `signing_key` and print the public PEM.
    Keygen {
        /// Overwrite an existing key. Every sidecar pinning the old key
        /// will then reject every new ticket until it refetches /pubkey.
        #[arg(long)]
        force: bool,
    },
    /// Print the public PEM for the configured signing key.
    ShowPubkey,
}

fn load_or_create_key(path: &Path) -> Result<SigningKey> {
    if path.exists() {
        return keys::load_signing(path)
            .with_context(|| format!("loading signing key {}", path.display()));
    }
    let key = keys::generate();
    keys::save_signing(path, &key)
        .with_context(|| format!("writing signing key {}", path.display()))?;
    tracing::warn!(path = %path.display(), "no signing key found; generated one (mode 0600)");
    Ok(key)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    let cfg = Config::load(&cli.config)?;

    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Keygen { force } => {
            if cfg.signing_key.exists() && !force {
                bail!(
                    "{} exists; pass --force to replace it",
                    cfg.signing_key.display()
                );
            }
            let key = keys::generate();
            keys::save_signing(&cfg.signing_key, &key)?;
            eprintln!("wrote {}", cfg.signing_key.display());
            print!("{}", keys::verifying_pem(&key.verifying_key())?);
        }
        Cmd::ShowPubkey => {
            let key = keys::load_signing(&cfg.signing_key)
                .with_context(|| format!("loading signing key {}", cfg.signing_key.display()))?;
            print!("{}", keys::verifying_pem(&key.verifying_key())?);
        }
        Cmd::Serve => {
            let key = load_or_create_key(&cfg.signing_key)?;
            let addr = cfg.listen_addr()?;
            let app = Arc::new(server::App::new(cfg, key)?);
            tracing::info!(
                listen = %addr,
                public_url = app.cfg.public_url(),
                client_id = %app.oauth.client.client_metadata.client_id,
                dev = app.cfg.dev_mode(),
                ttl_secs = app.cfg.ticket_ttl_secs,
                "auth up"
            );
            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("binding {addr}"))?;
            axum::serve(listener, server::router(app))
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                    tracing::info!("shutting down");
                })
                .await?;
        }
    }
    Ok(())
}

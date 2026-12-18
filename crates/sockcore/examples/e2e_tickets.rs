//! test tickets and passes for e2e/run.sh: a throwaway key pair, one
//! ticket per case and one pass file per case.
//!
//!   cargo run -p sockcore --example e2e_tickets -- <outdir>
//!
//! writes auth.pub (what the sidecar pins), four tickets signed the way
//! auth signs them, and pass files the way the helper writes them (plus
//! revoked.list), so the verdicts can be exercised without a PDS or a
//! browser. the key never leaves <outdir>; nothing here is a credential
//! anywhere else.
use sockcore::pass::{self, Pass};
use sockcore::ticket::{keys, Ticket};
use std::fs;

fn main() -> anyhow::Result<()> {
    let out = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: e2e_tickets <outdir>"))?;
    fs::create_dir_all(&out)?;
    let key = keys::generate();
    let other = keys::generate();
    fs::write(
        format!("{out}/auth.pub"),
        keys::verifying_pem(&key.verifying_key())?,
    )?;
    let hour = chrono::Duration::hours(1);
    let ticket = |who: &str| {
        Ticket::new(
            format!("did:plc:e2e{who}"),
            Some(format!("{who}.fojo.lan")),
            hour,
        )
    };
    let write = |name: &str, t: String| fs::write(format!("{out}/{name}.ticket"), t);

    // two signed-in players; the test puts one of them on the standing list
    write("joanna", ticket("joanna").sign(&sockcore::Wire::FOJO, &key))?;
    write("velvet", ticket("velvet").sign(&sockcore::Wire::FOJO, &key))?;
    // ran out two hours ago
    let mut old = ticket("joanna");
    old.iat -= chrono::Duration::hours(3);
    old.exp -= chrono::Duration::hours(3);
    write("expired", old.sign(&sockcore::Wire::FOJO, &key))?;
    // signed by a key the server does not pin
    write(
        "forged",
        ticket("joanna").sign(&sockcore::Wire::FOJO, &other),
    )?;

    // pass files, shaped like the helper's pass.json: the pass, the device
    // key's seed, and exp_unix for pd's own clock check
    let month = chrono::Duration::days(30);
    let pass_file = |name: &str, pass: &str, device: &ed25519_dalek::SigningKey, exp_unix: i64| {
        let doc = serde_json::json!({
            "version": 1,
            "pass": pass,
            "key": pass::to_hex(&device.to_bytes()),
            "exp_unix": exp_unix,
        });
        fs::write(
            format!("{out}/{name}.pass.json"),
            serde_json::to_vec_pretty(&doc).expect("json"),
        )
    };
    let new_pass = |who: &str, device: &ed25519_dalek::SigningKey| {
        Pass::new(
            format!("did:plc:e2e{who}"),
            Some(format!("{who}.fojo.lan")),
            &device.verifying_key(),
            month,
        )
    };
    // joanna's machine: a good pass and the key it names
    let joanna_dev = keys::generate();
    let joanna = new_pass("joanna", &joanna_dev);
    let joanna_str = joanna.sign(&sockcore::Wire::FOJO, &key);
    pass_file("joanna", &joanna_str, &joanna_dev, joanna.exp.timestamp())?;
    // a copy of joanna's pass off the wire, on a machine with another key
    pass_file(
        "stolen",
        &joanna_str,
        &keys::generate(),
        joanna.exp.timestamp(),
    )?;
    // velvet's machine, good in every way, and on the revoked list
    let velvet_dev = keys::generate();
    let velvet = new_pass("velvet", &velvet_dev);
    pass_file(
        "revoked",
        &velvet.sign(&sockcore::Wire::FOJO, &key),
        &velvet_dev,
        velvet.exp.timestamp(),
    )?;
    fs::write(
        format!("{out}/revoked.list"),
        format!("# e2e: velvet's laptop\nkey:{}\n", velvet.key),
    )?;
    // ran out yesterday, in a file whose exp_unix says otherwise (so pd
    // still sends it and the server is the one to refuse)
    let late_dev = keys::generate();
    let mut late = new_pass("joanna", &late_dev);
    late.iat -= chrono::Duration::days(31);
    late.exp -= chrono::Duration::days(31);
    pass_file(
        "expired",
        &late.sign(&sockcore::Wire::FOJO, &key),
        &late_dev,
        joanna.exp.timestamp(),
    )?;
    Ok(())
}

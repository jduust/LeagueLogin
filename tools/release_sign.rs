//! Release signing for League Login updates (dev tool, not shipped).
//!
//!   release-sign keygen                 create the key pair (once)
//!   release-sign sign <exe> <version>   write <exe>.sig
//!   release-sign verify <exe> <version> check a signature with the built-in key
//!
//! The private key is kept at `%USERPROFILE%\.leaguelogin\update-signing.key`
//! (or `LEAGUELOGIN_SIGNING_KEY`). Back it up: without it you can't publish
//! background updates (users would have to install the MSI manually).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use leaguelogin::update;

fn key_path() -> PathBuf {
    if let Some(p) = std::env::var_os("LEAGUELOGIN_SIGNING_KEY") {
        return p.into();
    }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".leaguelogin").join("update-signing.key")
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("keygen") => {
            let kp = key_path();
            if kp.exists() {
                bail!("{} already exists — refusing to overwrite", kp.display());
            }
            let mut seed = zeroize::Zeroizing::new([0u8; 32]);
            getrandom::fill(&mut *seed).map_err(|e| anyhow!("{e}"))?;
            let sk = SigningKey::from_bytes(&seed);
            std::fs::create_dir_all(kp.parent().unwrap())?;
            std::fs::write(&kp, b64().encode(*seed))?;
            let pubpath = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("update-signing.pub");
            std::fs::write(&pubpath, b64().encode(sk.verifying_key().to_bytes()))?;
            println!("private key: {}  (back this up, keep it secret)", kp.display());
            println!("public key:  {}", pubpath.display());
        }
        Some("sign") => {
            let (exe, ver) = (args.get(1).context("exe")?, args.get(2).context("version")?);
            let ver = update::parse_version(ver).context("bad version")?;
            let seed = zeroize::Zeroizing::new(b64().decode(std::fs::read_to_string(key_path())?.trim())?);
            let seed: [u8; 32] = seed.as_slice().try_into().map_err(|_| anyhow!("bad key"))?;
            let sk = SigningKey::from_bytes(&seed);
            let msg = update::signed_message(ver, &update::sha256_file(exe.as_ref())?);
            let sig = b64().encode(sk.sign(&msg).to_bytes());
            let out = format!("{exe}.sig");
            std::fs::write(&out, &sig)?;
            update::verify(exe.as_ref(), &sig, ver).context("self-check failed: key doesn't match update-signing.pub")?;
            println!("signed {} as v{} -> {out}", exe, update::fmt(ver));
        }
        Some("verify") => {
            let (exe, ver) = (args.get(1).context("exe")?, args.get(2).context("version")?);
            let ver = update::parse_version(ver).context("bad version")?;
            let sig = std::fs::read_to_string(format!("{exe}.sig"))?;
            update::verify(exe.as_ref(), &sig, ver)?;
            println!("ok");
        }
        _ => bail!("usage: release-sign keygen | sign <exe> <version> | verify <exe> <version>"),
    }
    Ok(())
}

//! Checks a release feed the way the app's updater does: for every platform entry, the archive named by its url
//! (found in the given directory) must verify against the feed's signature, the config's public key and the feed's
//! version, using `updater_core::verify_release`, the function the client calls.
use std::path::Path;
use std::str::FromStr;
use std::{env, fs};

use updater_core::{Version, verify_release};

const USAGE: &str = "usage: verify-update-feed <latest.json> <archive directory> <config>";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let feed_path = args.next().ok_or(USAGE)?;
    let directory = args.next().ok_or(USAGE)?;
    let config_path = args.next().ok_or(USAGE)?;
    if args.next().is_some() {
        return Err(USAGE.into());
    }

    let feed: serde_json::Value = serde_json::from_slice(&fs::read(feed_path)?)?;
    let config: serde_json::Value = serde_json::from_slice(&fs::read(config_path)?)?;
    let pubkey = config
        .pointer("/updater/pubkey")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or("Config is missing updater.pubkey")?;
    let version = Version::from_str(
        feed.get("version")
            .and_then(serde_json::Value::as_str)
            .ok_or("Feed has no version")?
            .trim_start_matches('v'),
    )?;
    let platforms = feed
        .get("platforms")
        .and_then(serde_json::Value::as_object)
        .filter(|platforms| !platforms.is_empty())
        .ok_or("Feed has no platforms")?;

    for (name, entry) in platforms {
        let url = entry
            .get("url")
            .and_then(serde_json::Value::as_str)
            .ok_or("Entry has no url")?;
        let signature = entry
            .get("signature")
            .and_then(serde_json::Value::as_str)
            .ok_or("Entry has no signature")?;
        let file = url
            .rsplit('/')
            .next()
            .filter(|file| !file.is_empty())
            .ok_or("Entry url has no file name")?;
        let archive = fs::read(Path::new(&directory).join(file))?;
        verify_release(&archive, signature.trim(), pubkey, &version)
            .map_err(|error| format!("{name}: {error}"))?;
        println!("Verified {name} ({file}) for {version}");
    }
    Ok(())
}

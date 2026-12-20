//! The update feed a packaged build reads: the channel's updater config, taken from the same
//! `packaging/config/desktop.conf` files `packaging/bundle.py` merges, with URL tokens filled in.

use serde_json::Value;
use takeaway_desktop_identity::Channel;

use crate::platform::package::{BundleType, Os};

const BASE: &str = include_str!("../../../packaging/config/desktop.conf.json");
const STAGING: &str = include_str!("../../../packaging/config/desktop.conf.staging.json");
const NIGHTLY: &str = include_str!("../../../packaging/config/desktop.conf.nightly.json");
const NIGHTLY_MACOS: &str =
    include_str!("../../../packaging/config/desktop.conf.nightly-macos.json");
const STABLE: &str = include_str!("../../../packaging/config/desktop.conf.stable.json");
const STABLE_MACOS: &str = include_str!("../../../packaging/config/desktop.conf.stable-macos.json");

/// Rehearsals only: another feed for this build's signed updates. The signing key stays the
/// compiled one, so only artifacts signed with it install.
pub const ENDPOINT_OVERRIDE: &str = "TAKEAWAY_NATIVE_UPDATE_URL";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    /// With `{{current_version}}` left for the update checker.
    pub endpoints: Vec<String>,
    /// The release's platform key, as `desktop-release-platforms.json` names it.
    pub target: String,
    pub pubkey: String,
}

/// The installer name the endpoints carry as `{{bundle_type}}`.
fn installer(bundle: BundleType) -> &'static str {
    match bundle {
        BundleType::App => "app",
        BundleType::AppImage => "appimage",
        BundleType::Deb => "deb",
        BundleType::Rpm => "rpm",
        BundleType::Nsis => "nsis",
        BundleType::Msi => "msi",
    }
}

fn os_name(os: Os) -> &'static str {
    match os {
        Os::MacOs => "darwin",
        Os::Linux => "linux",
        Os::Windows => "windows",
    }
}

/// The config overlays merged over `desktop.conf.json` for the channel and OS.
fn configs(channel: Channel, os: Os) -> &'static [&'static str] {
    match (channel, os) {
        (Channel::Dev, _) => &[],
        (Channel::Staging, _) => &[STAGING],
        (Channel::Nightly, Os::MacOs) => &[NIGHTLY, NIGHTLY_MACOS],
        (Channel::Nightly, _) => &[NIGHTLY],
        (Channel::Stable, Os::MacOs) => &[STABLE, STABLE_MACOS],
        (Channel::Stable, _) => &[STABLE],
    }
}

/// Feed for this channel and package, or `None` where updates are off (all but staging and stable
/// on macOS) and in a `--profile` run (not `channel_run`), which shares the package with the
/// channel's own runs. An override endpoint replaces the feed even there.
pub fn feed(
    channel: Channel,
    channel_run: bool,
    os: Os,
    arch: &str,
    bundle: BundleType,
    endpoint_override: Option<String>,
) -> Option<Feed> {
    let mut active = false;
    let mut endpoints = Vec::new();
    let mut pubkey = String::new();
    for source in std::iter::once(&BASE).chain(configs(channel, os)) {
        let config: Value = serde_json::from_str(source).expect("desktop.conf is valid JSON");
        let updater = config
            .get("updater")
            .unwrap_or_else(|| &config["plugins"]["updater"]);
        if let Some(value) = updater["active"].as_bool() {
            active = value;
        }
        if let Some(value) = updater["endpoints"].as_array() {
            endpoints = value
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if let Some(value) = updater["pubkey"].as_str() {
            pubkey = value.to_owned();
        }
    }
    match endpoint_override {
        Some(endpoint) => endpoints = vec![endpoint],
        None if !active || !channel_run => return None,
        None => {}
    }
    let (os, installer) = (os_name(os), installer(bundle));
    let endpoints = endpoints
        .into_iter()
        .map(|endpoint| {
            endpoint
                .replace("{{target}}", os)
                .replace("{{arch}}", arch)
                .replace("{{bundle_type}}", installer)
        })
        .collect();
    let target = match bundle {
        BundleType::App => format!("{os}-{arch}"),
        _ => format!("{os}-{arch}-{installer}"),
    };
    Some(Feed {
        endpoints,
        target,
        pubkey,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_and_stable_on_macos_update_from_a_feed_we_host() {
        for channel in Channel::ALL {
            for os in [Os::MacOs, Os::Windows, Os::Linux] {
                let feed = feed(channel, true, os, "aarch64", BundleType::App, None);
                let hosted =
                    channel == Channel::Staging || (channel == Channel::Stable && os == Os::MacOs);
                assert_eq!(feed.is_some(), hosted, "{channel:?} on {os:?}");
            }
        }
        let mac =
            |channel| feed(channel, true, Os::MacOs, "aarch64", BundleType::App, None).unwrap();
        let staging = mac(Channel::Staging);
        assert_eq!(
            staging.endpoints,
            ["https://takeaway-staging.theconveniencestore.ai/latest.json"]
        );
        assert_eq!(staging.target, "darwin-aarch64");
        assert!(!staging.pubkey.is_empty());
        let stable = mac(Channel::Stable);
        assert_eq!(
            stable.endpoints,
            ["https://takeaway-downloads.theconveniencestore.ai/latest.json"]
        );
        assert_eq!(stable.target, "darwin-aarch64");
        assert!(!stable.pubkey.is_empty());
        assert_ne!(stable.pubkey, staging.pubkey);
        assert!(
            feed(
                Channel::Staging,
                false,
                Os::MacOs,
                "aarch64",
                BundleType::App,
                None
            )
            .is_none()
        );
    }

    /// A key the updater can't parse, such as one of another algorithm, would leave that channel
    /// unable to install any update.
    #[test]
    fn every_shipped_updater_key_parses() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/packaging/config");
        let mut keys = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let config: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let Some(pubkey) = config
                .pointer("/updater/pubkey")
                .and_then(Value::as_str)
                .filter(|pubkey| !pubkey.is_empty())
            else {
                continue;
            };
            desktop_runtime::updater::decode_pubkey(pubkey)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            keys += 1;
        }
        assert!(keys >= 2, "only {keys} updater keys in {dir}");
    }
}

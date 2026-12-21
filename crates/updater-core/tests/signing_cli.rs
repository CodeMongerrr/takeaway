use std::fs;
use std::process::Command;

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign::KeyPair;

const VERIFY_BIN: &str = env!("CARGO_BIN_EXE_verify-updater-signature");

#[test]
fn verify_cli_accepts_a_good_signature_and_rejects_a_tampered_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let artifact_path = dir.path().join("Takeaway_1.0.0_x64-setup.exe");
    let sig_path = dir.path().join("Takeaway_1.0.0_x64-setup.exe.sig");
    fs::write(&artifact_path, b"signed-installer-payload").unwrap();

    let KeyPair { pk, sk } = KeyPair::generate_unencrypted_keypair().unwrap();
    let pubkey_b64 = STANDARD.encode(pk.to_box().unwrap().to_string());
    let signature = updater_core::sign_artifact_with_filename(
        b"signed-installer-payload",
        Some("Takeaway_1.0.0_x64-setup.exe"),
        Some("1.0.0"),
        &sk.to_box(None).unwrap().to_string(),
        None,
    )
    .unwrap();
    fs::write(&sig_path, signature).unwrap();
    let config = dir.path().join("updater.conf.json");
    fs::write(
        &config,
        serde_json::json!({ "updater": { "pubkey": pubkey_b64 } }).to_string(),
    )
    .unwrap();

    let good = Command::new(VERIFY_BIN)
        .args([&artifact_path, &sig_path, &config])
        .output()
        .unwrap();
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    fs::write(&artifact_path, b"tampered-installer-payload").unwrap();
    let tampered = Command::new(VERIFY_BIN)
        .args([&artifact_path, &sig_path, &config])
        .output()
        .unwrap();
    assert!(!tampered.status.success());
}

#[test]
fn feed_check_uses_the_clients_release_verification_on_every_entry() {
    const FEED_BIN: &str = env!("CARGO_BIN_EXE_verify-update-feed");
    let dir = tempfile::tempdir().unwrap();
    let KeyPair { pk, sk } = KeyPair::generate_unencrypted_keypair().unwrap();
    let pubkey_b64 = STANDARD.encode(pk.to_box().unwrap().to_string());
    let secret = sk.to_box(None).unwrap().to_string();
    let config = dir.path().join("config.json");
    fs::write(
        &config,
        serde_json::json!({ "updater": { "pubkey": pubkey_b64 } }).to_string(),
    )
    .unwrap();

    let sign = |bytes: &[u8], name: &str, version: &str| {
        updater_core::sign_artifact_with_filename(bytes, Some(name), Some(version), &secret, None)
            .unwrap()
    };
    let write_feed = |gz_signature: &str, zst_signature: &str| {
        let feed = dir.path().join("latest.json");
        fs::write(
            &feed,
            serde_json::json!({
                "version": "1.2.3",
                "platforms": {
                    "darwin-aarch64": { "url": "https://example.test/releases/1.2.3/T.app.tar.gz", "signature": gz_signature },
                    "darwin-aarch64-zst": { "url": "https://example.test/releases/1.2.3/T.app.tar.zst", "signature": zst_signature },
                }
            })
            .to_string(),
        )
        .unwrap();
        feed
    };
    let run = |feed: &std::path::Path| {
        Command::new(FEED_BIN)
            .args([feed, dir.path(), config.as_path()])
            .output()
            .unwrap()
    };
    fs::write(dir.path().join("T.app.tar.gz"), b"gz bytes").unwrap();
    fs::write(dir.path().join("T.app.tar.zst"), b"zst bytes").unwrap();

    let good = write_feed(
        &sign(b"gz bytes", "T.app.tar.gz", "1.2.3"),
        &sign(b"zst bytes", "T.app.tar.zst", "1.2.3"),
    );
    assert!(run(&good).status.success());

    // Nonempty text that is not a signature, a signature of other bytes, and a signature for another version all fail.
    let placeholder = write_feed(
        "not a signature",
        &sign(b"zst bytes", "T.app.tar.zst", "1.2.3"),
    );
    assert!(!run(&placeholder).status.success());
    let other_bytes = write_feed(
        &sign(b"gz bytes", "T.app.tar.gz", "1.2.3"),
        &sign(b"other bytes", "T.app.tar.zst", "1.2.3"),
    );
    assert!(!run(&other_bytes).status.success());
    let old_version = write_feed(
        &sign(b"gz bytes", "T.app.tar.gz", "1.2.3"),
        &sign(b"zst bytes", "T.app.tar.zst", "1.2.2"),
    );
    assert!(!run(&old_version).status.success());
}

#[cfg(target_os = "macos")]
use std::{
    collections::BTreeSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(target_os = "macos")]
const SONIQO_SWIFT_MACOS_DEPLOYMENT_TARGET: &str = "14.2";

#[cfg(target_os = "macos")]
fn swift_runtime_rpaths() -> Vec<String> {
    let mut paths = BTreeSet::from([PathBuf::from("/usr/lib/swift")]);

    if let Some(swift_bin) = swift_bin_path()
        && let Some(toolchain_root) = swift_bin
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
    {
        paths.insert(toolchain_root.join("lib/swift/macosx"));
    }

    paths
        .into_iter()
        .filter(|path| path.exists())
        .map(|path| path.display().to_string())
        .collect()
}

#[cfg(target_os = "macos")]
fn swift_bin_path() -> Option<PathBuf> {
    let output = xcrun(None).args(["--find", "swift"]).output().ok()?;

    if !output.status.success() {
        return None;
    }

    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(target_os = "macos")]
fn xcrun(developer_dir: Option<&Path>) -> Command {
    let mut command = Command::new("xcrun");
    if let Some(developer_dir) = developer_dir {
        command.env("DEVELOPER_DIR", developer_dir);
    }
    command
}

#[cfg(target_os = "macos")]
fn target_is_macos_apple_silicon() -> bool {
    env::var("CARGO_CFG_TARGET_OS").is_ok_and(|value| value == "macos")
        && env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|value| value == "aarch64")
}

#[cfg(target_os = "macos")]
fn run_command(mut command: Command, context: &str) {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("failed to run {context}: {error}"));

    if !output.status.success() {
        panic!(
            "{context} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(target_os = "macos")]
fn prepare_swift_package(swift_build_dir: &Path) {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"),
    );
    let swift_package_dir = manifest_dir.join("swift-lib");

    let mut command = Command::new("swift");
    command
        .arg("package")
        .arg("--package-path")
        .arg(&swift_package_dir)
        .arg("--scratch-path")
        .arg(swift_build_dir)
        .arg("resolve");
    run_command(command, "resolving Soniqo Swift dependencies");

    patch_speech_swift_manifest(swift_build_dir);
    patch_huggingface_transfer_anonymous_hub_auth(swift_build_dir);
    patch_parakeet_streaming_offline_mode(swift_build_dir);
}

#[cfg(target_os = "macos")]
fn patch_speech_swift_manifest(swift_build_dir: &Path) {
    let manifest = swift_build_dir
        .join("checkouts")
        .join("speech-swift")
        .join("Package.swift");
    let target = format!(".macOS(\"{SONIQO_SWIFT_MACOS_DEPLOYMENT_TARGET}\")");
    let contents = fs::read_to_string(&manifest).unwrap_or_else(|error| {
        panic!(
            "failed to read Soniqo speech-swift manifest {}: {error}",
            manifest.display()
        )
    });

    if contents.contains(&target) {
        return;
    }

    let patched = contents.replace(".macOS(\"15.0\")", &target);
    if patched == contents {
        panic!(
            "failed to patch Soniqo speech-swift manifest {}; expected macOS 15.0 platform declaration",
            manifest.display()
        );
    }

    let mut permissions = fs::metadata(&manifest)
        .unwrap_or_else(|error| {
            panic!(
                "failed to read permissions for Soniqo speech-swift manifest {}: {error}",
                manifest.display()
            )
        })
        .permissions();
    if permissions.readonly() {
        permissions.set_mode(permissions.mode() | 0o200);
        fs::set_permissions(&manifest, permissions).unwrap_or_else(|error| {
            panic!(
                "failed to make Soniqo speech-swift manifest writable {}: {error}",
                manifest.display()
            )
        });
    }

    fs::write(&manifest, patched).unwrap_or_else(|error| {
        panic!(
            "failed to patch Soniqo speech-swift manifest {}: {error}",
            manifest.display()
        )
    });
}

#[cfg(target_os = "macos")]
include!("src/hub_anonymous.rs");

#[cfg(target_os = "macos")]
fn patch_huggingface_transfer_anonymous_hub_auth(swift_build_dir: &Path) {
    let path = swift_build_dir
        .join("checkouts")
        .join("speech-swift")
        .join("Sources")
        .join("AudioCommon")
        .join("HuggingFaceTransfer.swift");
    let contents = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "failed to read Soniqo HuggingFace transfer source {}: {error}",
            path.display()
        )
    });
    let patched = patch_huggingface_transfer_source(&contents).unwrap_or_else(|error| {
        panic!(
            "failed to patch Soniqo HuggingFace transfer anonymous Hub auth in {}: {error}",
            path.display()
        )
    });

    if patched == contents {
        return;
    }

    let mut permissions = fs::metadata(&path)
        .unwrap_or_else(|error| {
            panic!(
                "failed to read permissions for Soniqo HuggingFace transfer source {}: {error}",
                path.display()
            )
        })
        .permissions();
    if permissions.readonly() {
        permissions.set_mode(permissions.mode() | 0o200);
        fs::set_permissions(&path, permissions).unwrap_or_else(|error| {
            panic!(
                "failed to make Soniqo HuggingFace transfer source writable {}: {error}",
                path.display()
            )
        });
    }

    fs::write(&path, patched).unwrap_or_else(|error| {
        panic!(
            "failed to patch Soniqo HuggingFace transfer source {}: {error}",
            path.display()
        )
    });
}

#[cfg(target_os = "macos")]
include!("src/streaming_offline.rs");

#[cfg(target_os = "macos")]
fn patch_parakeet_streaming_offline_mode(swift_build_dir: &Path) {
    let path = swift_build_dir
        .join("checkouts")
        .join("speech-swift")
        .join("Sources")
        .join("ParakeetStreamingASR")
        .join("ParakeetStreamingASR.swift");
    let contents = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "failed to read Soniqo Parakeet streaming source {}: {error}",
            path.display()
        )
    });
    let patched = patch_parakeet_streaming_source(&contents).unwrap_or_else(|error| {
        panic!(
            "failed to patch Soniqo Parakeet streaming offline mode in {}: {error}",
            path.display()
        )
    });

    if patched == contents {
        return;
    }

    let mut permissions = fs::metadata(&path)
        .unwrap_or_else(|error| {
            panic!(
                "failed to read permissions for Soniqo Parakeet streaming source {}: {error}",
                path.display()
            )
        })
        .permissions();
    if permissions.readonly() {
        permissions.set_mode(permissions.mode() | 0o200);
        fs::set_permissions(&path, permissions).unwrap_or_else(|error| {
            panic!(
                "failed to make Soniqo Parakeet streaming source writable {}: {error}",
                path.display()
            )
        });
    }

    fs::write(&path, patched).unwrap_or_else(|error| {
        panic!(
            "failed to patch Soniqo Parakeet streaming source {}: {error}",
            path.display()
        )
    });
}

fn main() {
    #[cfg(target_os = "macos")]
    {
        if !target_is_macos_apple_silicon() {
            println!(
                "cargo:warning=Soniqo speech-swift linking is only available on macOS Apple Silicon"
            );
            return;
        }

        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
        let swift_build_dir = out_dir.join("swift-rs").join("soniqo-swift");
        prepare_swift_package(&swift_build_dir);

        swift_rs::SwiftLinker::new(SONIQO_SWIFT_MACOS_DEPLOYMENT_TARGET)
            .with_package("soniqo-swift", "./swift-lib/")
            .link();

        // No MLX shader library: every speech model this crate loads runs on Core ML, and MLX
        // is never initialised, so building the 100 MB metallib only cost build time.

        for path in swift_runtime_rpaths() {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{path}");
        }

        println!("cargo:rustc-link-lib=c++");
        println!("cargo:rerun-if-changed=swift-lib/src");
        println!("cargo:rerun-if-changed=swift-lib/Package.swift");
        println!("cargo:rerun-if-changed=swift-lib/Package.resolved");
    }

    #[cfg(not(target_os = "macos"))]
    {
        println!(
            "cargo:warning=Soniqo speech-swift linking is only available on macOS Apple Silicon"
        );
    }
}

use takeaway_asset_download::Asset;

/// Downloaded on first use rather than shipped: 26.5 MB, a quarter of the app download.
pub static ASSET: Asset = Asset {
    file: concat!(
        "841645a9b5109369",
        "858ca89695e8b23e",
        "cfd4486b30bdd5cb",
        "3f99fef8d1c29205",
        ".onnx"
    ),
    sha256: concat!(
        "841645a9b5109369",
        "858ca89695e8b23e",
        "cfd4486b30bdd5cb",
        "3f99fef8d1c29205"
    ),
    size: 26543975,
    bundled: Some(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/onnx/embedding.onnx"
    )),
};

/// How long a first run waits for the download before it goes on without speaker matching.
pub const DOWNLOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub const INPUT_NAME: &str = "feats";
pub const OUTPUT_NAME: &str = "embs";

pub const SAMPLE_RATE_HZ: u32 = 16000;
pub const NUM_MEL_BINS: usize = 80;
pub const EMBEDDING_DIM: usize = 256;

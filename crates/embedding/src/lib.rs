mod error;

pub use error::*;

#[cfg(feature = "onnx")]
pub mod onnx;

#[cfg(feature = "onnx")]
pub use onnx::model::{ASSET, DOWNLOAD_WAIT};
#[cfg(feature = "onnx")]
pub use onnx::{EMBEDDING_DIM, EmbeddingConfig, EmbeddingExtractor, SAMPLE_RATE_HZ};

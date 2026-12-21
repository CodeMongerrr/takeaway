use std::fmt;
use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;

const MINISIGN_COMMENT_PREFIX: &str = "untrusted comment:";

#[derive(Debug)]
pub enum Error {
    InvalidPrivateKey(String),
    Sign(minisign::PError),
    Base64(base64::DecodeError),
    Utf8(std::str::Utf8Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPrivateKey(reason) => write!(f, "invalid private key: {reason}"),
            Self::Sign(error) => error.fmt(f),
            Self::Base64(error) => error.fmt(f),
            Self::Utf8(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<minisign::PError> for Error {
    fn from(error: minisign::PError) -> Self {
        Self::Sign(error)
    }
}

impl From<base64::DecodeError> for Error {
    fn from(error: base64::DecodeError) -> Self {
        Self::Base64(error)
    }
}

impl From<std::str::Utf8Error> for Error {
    fn from(error: std::str::Utf8Error) -> Self {
        Self::Utf8(error)
    }
}

fn base64_to_utf8(value: &str) -> Result<String> {
    let decoded = base64::engine::general_purpose::STANDARD.decode(value)?;
    Ok(std::str::from_utf8(&decoded)?.to_string())
}

/// Signs raw artifact bytes with a minisign private key and returns the single-line
/// base64-encoded minisign signature block the updater verifies.
///
/// Accepts either raw multiline minisign secret key text or a base64-encoded copy of
/// that text (as stored in `UPDATER_SIGNING_PRIVATE_KEY`). Supports both unencrypted
/// secret keys and password-encrypted secret keys (defaulting to an empty password
/// when `password` is `None` or empty, without ever prompting interactively).
pub fn sign_artifact(data: &[u8], private_key: &str, password: Option<&str>) -> Result<String> {
    sign_artifact_with_filename(data, None, None, private_key, password)
}

/// Signs raw artifact bytes like [`sign_artifact`], optionally recording `filename` and the
/// release `version` in the minisign trusted comment
/// (`timestamp:<unix>\tfile:<filename>\tversion:<version>`). The signature covers that comment,
/// so the updater can trust the version it names.
pub fn sign_artifact_with_filename(
    data: &[u8],
    filename: Option<&str>,
    version: Option<&str>,
    private_key: &str,
    password: Option<&str>,
) -> Result<String> {
    let secret_key = unlock_secret_key(private_key, password)?;
    let usable = |value: &&str| !value.is_empty() && !value.contains(['\r', '\n', '\t']);
    let file = filename.filter(usable).map(|name| format!("\tfile:{name}"));
    let version = version
        .filter(usable)
        .map(|version| format!("\tversion:{version}"));
    let trusted_comment = (file.is_some() || version.is_some()).then(|| {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        format!(
            "timestamp:{timestamp}{}{}",
            file.unwrap_or_default(),
            version.unwrap_or_default()
        )
    });

    let signature_box = minisign::sign(
        None,
        &secret_key,
        Cursor::new(data),
        trusted_comment.as_deref(),
        None,
    )?;

    Ok(base64::engine::general_purpose::STANDARD.encode(signature_box.to_string()))
}

fn unlock_secret_key(private_key: &str, password: Option<&str>) -> Result<minisign::SecretKey> {
    let trimmed = private_key.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidPrivateKey("private key is empty".to_string()));
    }

    let key_box_text = if trimmed.starts_with(MINISIGN_COMMENT_PREFIX) {
        trimmed.to_string()
    } else {
        let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        let decoded = base64_to_utf8(&compact)?;
        if !decoded.trim_start().starts_with(MINISIGN_COMMENT_PREFIX) {
            return Err(Error::InvalidPrivateKey(
                "decoded private key is missing minisign header".to_string(),
            ));
        }
        decoded
    };

    let sk_box = minisign::SecretKeyBox::from_string(&key_box_text)?;
    match password {
        Some(password) if !password.is_empty() => {
            Ok(sk_box.into_secret_key(Some(password.to_string()))?)
        }
        // Try unencrypted first so passwordless keys succeed without running scrypt,
        // then fall back to an explicit empty password so encrypted keys never trigger
        // minisign's interactive TTY prompt.
        _ => match sk_box.clone().into_unencrypted_secret_key() {
            Ok(secret_key) => Ok(secret_key),
            Err(err) if matches!(err.kind(), minisign::ErrorKind::Verify) => Err(err.into()),
            Err(_) => Ok(sk_box.into_secret_key(Some(String::new()))?),
        },
    }
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use minisign::KeyPair;
    use minisign_verify::{PublicKey, Signature};

    use super::*;

    fn verify(data: &[u8], signature: &str, pk: &minisign::PublicKey) -> bool {
        let public = PublicKey::decode(&pk.to_box().unwrap().to_string()).unwrap();
        let signature = Signature::decode(&base64_to_utf8(signature).unwrap()).unwrap();
        public.verify(data, &signature, true).is_ok()
    }

    #[test]
    fn signs_and_verifies_password_protected_keys_raw_and_base64() {
        let password = "correct-horse-battery-staple";
        let KeyPair { pk, sk } =
            KeyPair::generate_encrypted_keypair(Some(password.to_string())).unwrap();
        let raw_secret = sk.to_box(None).unwrap().to_string();
        let b64_secret = STANDARD.encode(&raw_secret);
        let artifact = b"takeaway-release-artifact-bytes";

        for secret in [&raw_secret, &b64_secret] {
            let signature = sign_artifact(artifact, secret, Some(password)).unwrap();
            assert!(!signature.contains('\n'));
            assert!(verify(artifact, &signature, &pk));

            let mut tampered = artifact.to_vec();
            tampered[0] ^= 0xFF;
            assert!(!verify(&tampered, &signature, &pk));
        }

        assert!(sign_artifact(artifact, &b64_secret, Some("wrong-password")).is_err());
        assert!(sign_artifact(artifact, &b64_secret, None).is_err());
    }

    #[test]
    fn signs_and_verifies_unencrypted_and_empty_password_keys() {
        let artifact = b"updater-payload";

        let unencrypted = KeyPair::generate_unencrypted_keypair().unwrap();
        let raw_unencrypted = unencrypted.sk.to_box(None).unwrap().to_string();
        let b64_unencrypted = STANDARD.encode(&raw_unencrypted);

        for (secret, password) in [(&raw_unencrypted, None), (&b64_unencrypted, Some(""))] {
            let signature = sign_artifact_with_filename(
                artifact,
                Some("Takeaway.app.tar.gz"),
                None,
                secret,
                password,
            )
            .unwrap();
            assert!(verify(artifact, &signature, &unencrypted.pk));
            let decoded_sig = base64_to_utf8(&signature).unwrap();
            assert!(decoded_sig.contains("\tfile:Takeaway.app.tar.gz\n"));
        }

        let empty_pw = KeyPair::generate_encrypted_keypair(Some(String::new())).unwrap();
        let b64_empty_pw = STANDARD.encode(empty_pw.sk.to_box(None).unwrap().to_string());

        let signature = sign_artifact(artifact, &b64_empty_pw, None).unwrap();
        assert!(verify(artifact, &signature, &empty_pw.pk));
    }

    #[test]
    fn rejects_empty_or_non_minisign_private_keys() {
        assert!(sign_artifact(b"payload", "", None).is_err());
        assert!(sign_artifact(b"payload", &STANDARD.encode("not a minisign key"), None).is_err());
    }
}

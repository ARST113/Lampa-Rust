//! Only the Windows x64 executable changes. Resources and profiles stay in place.
use crate::commands::app::parse_ac3_version;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, sync::OnceLock, time::Duration};

const RELEASE: &str = "https://github.com/ARST113/Lampa-Rust/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const KEY: &str = include_str!("windows-update.pub");
static CHECK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static INSTALLED: OnceLock<String> = OnceLock::new();
type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Deserialize)]
struct Manifest {
    version: String,
    sha256: String,
    signature: String,
}

impl Manifest {
    fn verify(&self, key: &[u8]) -> Result<bool, Error> {
        let version = parse_ac3_version(&self.version).ok_or("invalid version")?;
        if self.version.starts_with('v') || hex::decode(&self.sha256)?.len() != 32 {
            return Err("invalid manifest".into());
        }
        let payload = format!("Lampa-Rust/windows-x64/{}/{}", self.version, self.sha256);
        UnparsedPublicKey::new(&ED25519, key)
            .verify(payload.as_bytes(), &hex::decode(&self.signature)?)
            .map_err(|_| "invalid update signature")?;
        Ok(version > parse_ac3_version(CURRENT).ok_or("invalid current version")?)
    }
}

async fn download(client: &reqwest::Client, url: String, limit: usize) -> Result<Vec<u8>, Error> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - data.len() {
            return Err("update exceeds size limit".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

fn replace(exe: &Path, bytes: &[u8], digest: &str) -> Result<(), Error> {
    if !bytes.starts_with(b"MZ") || hex::encode(Sha256::digest(bytes)) != digest {
        return Err("invalid executable or checksum".into());
    }
    let dir = exe.parent().ok_or("invalid executable path")?;
    let mut tmp = tempfile::Builder::new().suffix(".exe").tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    let tmp = tmp.into_temp_path();
    // Windows permits a running image to be renamed. The current session keeps
    // using the old image. Never delete an older backup if it is still in use.
    let backup = exe.with_extension("exe.previous");
    fs::rename(exe, &backup)?;
    if let Err(e) = tmp.persist_noclobber(exe) {
        if !exe.exists() {
            fs::rename(&backup, exe)?;
        }
        return Err(e.error.into());
    }
    Ok(())
}

async fn run() -> Result<Value, Error> {
    let _guard = CHECK.lock().await;
    if crate::store::is_dev_profile() || cfg!(debug_assertions) {
        return Ok(
            json!({"status":"unavailable","message":"Обновления отключены в режиме разработки."}),
        );
    }
    if INSTALLED.get().is_none() {
        let client = reqwest::Client::builder()
            .https_only(true)
            .user_agent("Lampa-Rust-Windows")
            .timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        let data = download(
            &client,
            format!("{RELEASE}/latest/download/lampa-windows-x64.json"),
            4096,
        )
        .await?;
        let manifest: Manifest = serde_json::from_slice(&data)?;
        if !manifest.verify(&hex::decode(KEY.trim())?)? {
            return Ok(
                json!({"status":"up-to-date","version":CURRENT,"message":"Установлена последняя версия Lampa Rust."}),
            );
        }
        let url = format!("{RELEASE}/download/v{}/lampa-desktop.exe", manifest.version);
        let bytes = download(&client, url, 64 * 1024 * 1024).await?;
        let exe = std::env::current_exe()?;
        let digest = manifest.sha256;
        tokio::task::spawn_blocking(move || replace(&exe, &bytes, &digest)).await??;
        let _ = INSTALLED.set(manifest.version);
    }
    Ok(
        json!({"status":"installed","version":INSTALLED.get(),"message":"Обновление установлено. Перезапустите Lampa Rust."}),
    )
}

pub async fn check() -> Value {
    match run().await {
        Ok(value) => {
            tracing::info!(%value, "Lampa Rust update");
            value
        }
        Err(error) => {
            tracing::warn!(%error, "Lampa Rust update failed");
            json!({"status":"error","url":RELEASE,"message":"Обновление не установлено. Проверьте сеть и доступ на запись в папку Lampa Rust."})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn only_signed_newer_windows_releases() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = key.public_key().as_ref();
        for (ver, expected) in [
            (CURRENT, false),
            ("1.6.0-ac3.24", false),
            ("9.0.0-ac3.1", true),
        ] {
            let hash = "ab".repeat(32);
            let sig = key.sign(format!("Lampa-Rust/windows-x64/{ver}/{hash}").as_bytes());
            let mut m = Manifest {
                version: ver.into(),
                sha256: hash,
                signature: hex::encode(sig),
            };
            assert_eq!(m.verify(public).unwrap(), expected);
            assert!(m.verify(&hex::decode(KEY.trim()).unwrap()).is_err());
            m.version = "9.0.1-ac3.1".into();
            assert!(m.verify(public).is_err());
        }
    }
    #[test]
    fn mismatched_bytes_preserve_exe_and_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lampa-desktop.exe");
        let profile = dir.path().join("LampaData");
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("config.json"), b"{}").unwrap();
        fs::write(&path, b"old").unwrap();
        let digest = hex::encode(Sha256::digest(b"MZnew"));
        assert!(replace(&path, b"MZbad", &digest).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        replace(&path, b"MZnew", &digest).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"MZnew");
        assert_eq!(
            fs::read(path.with_extension("exe.previous")).unwrap(),
            b"old"
        );
        assert_eq!(fs::read(profile.join("config.json")).unwrap(), b"{}");
    }
}

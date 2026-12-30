//! Versioned MCDK storage. Hold the state lock when changing active versions.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

use fs2::FileExt;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{CoreError, LocalIndex, Result};

pub const MAX_BINARY_SIZE: u64 = 64 * 1024 * 1024;
pub const RELEASE_API: &str =
    "https://api.github.com/repos/GitHub-Zero123/MCDevTool/releases/latest";
pub const DOWNLOAD_ROOT: &str = "https://github.com/GitHub-Zero123/MCDevTool/releases/download/";
pub const WINDOWS_ZIP: &str = "mcdk_win32_x64.zip";
const MEMBERS: [&str; 3] = ["mcdk.exe", "mcdev-lane-shim.dll", "mcdev-tracy-bridge.dll"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDigest {
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McdkVersion {
    pub version: String,
    pub tag: String,
    pub asset_name: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, FileDigest>,
}

impl McdkVersion {
    pub fn bundled() -> Self {
        serde_json::from_str(include_str!("../../../assets/mcdk/bundled.json"))
            .expect("invalid bundled MCDK manifest")
    }

    pub fn validate(&self) -> Result<Version> {
        let parsed = Version::parse(&self.version).map_err(|_| invalid("Invalid MCDK version"))?;
        if !parsed.pre.is_empty()
            || !parsed.build.is_empty()
            || self.version != parsed.to_string()
            || !(self.tag == self.version || self.tag == format!("v{}", self.version))
            || !matches!(self.asset_name.as_str(), "mcdk.exe" | WINDOWS_ZIP)
            || (!self.members.is_empty()
                && (self.asset_name != WINDOWS_ZIP
                    || self.members.len() != MEMBERS.len()
                    || !MEMBERS.iter().all(|name| {
                        self.members.get(*name).is_some_and(|f| {
                            (1..=MAX_BINARY_SIZE).contains(&f.size)
                                && f.sha256.len() == 64
                                && f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    })))
            || self.size < 256
            || self.size > MAX_BINARY_SIZE
            || self.sha256.len() != 64
            || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid("Invalid MCDK release manifest"));
        }
        Ok(parsed)
    }

    pub fn download_url(&self) -> Result<String> {
        self.validate()?;
        Ok(format!("{DOWNLOAD_ROOT}{}/{}", self.tag, self.asset_name))
    }

    pub fn supports_lanes(&self) -> bool {
        self.members.contains_key("mcdev-lane-shim.dll")
            && self.validate().is_ok_and(|v| v >= Version::new(1, 6, 5))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McdkPreferences {
    pub auto_update: bool,
    pub generation: u64,
}

impl Default for McdkPreferences {
    fn default() -> Self {
        Self {
            auto_update: true,
            generation: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledVersions {
    pub current: Option<McdkVersion>,
    pub previous: Option<McdkVersion>,
}

#[derive(Clone)]
pub struct McdkStore {
    index: LocalIndex,
}

impl McdkStore {
    pub fn new(index: LocalIndex) -> Self {
        Self { index }
    }

    pub fn root(&self) -> PathBuf {
        self.index
            .path()
            .parent()
            .expect("database parent")
            .join("tools/mcdk")
    }

    pub fn lock(&self, name: &str) -> Result<File> {
        if !matches!(name, "state" | "update") {
            return Err(invalid("Invalid MCDK lock"));
        }
        let root = self.root();
        fs::create_dir_all(&root).map_err(|e| CoreError::io(&root, e))?;
        let path = root.join(format!("{name}.lock"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| CoreError::io(&path, e))?;
        file.try_lock_exclusive().map_err(|e| {
            // Windows reports ERROR_LOCK_VIOLATION instead of WouldBlock.
            if e.kind() == std::io::ErrorKind::WouldBlock
                || e.raw_os_error().is_some_and(|code| {
                    Some(code) == fs2::lock_contended_error().raw_os_error()
                })
            {
                CoreError::Busy
            } else {
                CoreError::io(&path, e)
            }
        })?;
        Ok(file)
    }

    pub fn read<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> Result<T> {
        match self.index.setting(key)? {
            Some(value) => serde_json::from_str(&value).map_err(|e| CoreError::json(key, e)),
            None => Ok(T::default()),
        }
    }

    pub fn write<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value).map_err(|e| CoreError::json(key, e))?;
        self.index.set_setting(key, &json)
    }

    pub fn preferences(&self) -> Result<McdkPreferences> {
        self.read("mcdk.preferences")
    }

    pub fn set_auto_update(&self, enabled: bool) -> Result<()> {
        let _lock = self.lock("state")?;
        let old = self.preferences()?;
        self.write(
            "mcdk.preferences",
            &McdkPreferences {
                auto_update: enabled,
                generation: old.generation.saturating_add(1),
            },
        )
    }

    pub fn automatic_allowed(&self, generation: u64) -> Result<bool> {
        let preferences = self.preferences()?;
        Ok(preferences.auto_update && preferences.generation == generation)
    }

    pub fn installed(&self) -> Result<InstalledVersions> {
        self.read("mcdk.installed")
    }

    pub fn launch_target(&self, component_id: &str) -> Result<crate::ComponentSummary> {
        crate::DiscoveryService::new(self.index.clone()).get_indexed_metadata(component_id)
    }

    pub fn executable(&self, version: &McdkVersion) -> Result<PathBuf> {
        version.validate()?;
        Ok(self
            .root()
            .join("versions")
            .join(&version.version)
            .join("mcdk.exe"))
    }

    pub fn stage_download(&self, mut version: McdkVersion, source: &Path) -> Result<McdkVersion> {
        version.validate()?;
        if version.asset_name == "mcdk.exe" {
            self.stage(&version, source)?;
            return Ok(version);
        }
        let bytes = checked_bytes(source, version.size, &version.sha256)?;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|_| invalid("MCDK ZIP 格式错误"))?;
        if archive.len() != MEMBERS.len() {
            return Err(invalid("MCDK ZIP 文件清单不符"));
        }
        let unpacked = tempfile::tempdir_in(self.root()).map_err(|e| CoreError::io(source, e))?;
        version.members.clear();
        let mut remaining = MAX_BINARY_SIZE;
        for name in MEMBERS {
            let entry = archive
                .by_name(name)
                .map_err(|_| invalid("MCDK ZIP 缺少必需文件"))?;
            let size = entry.size();
            if !entry.is_file() || entry.is_symlink() || size == 0 || size > remaining {
                return Err(invalid("MCDK ZIP 成员类型或大小无效"));
            }
            remaining -= size;
            let mut bytes = Vec::new();
            entry
                .take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| CoreError::io(source, e))?;
            if bytes.len() as u64 != size {
                return Err(invalid("MCDK ZIP 成员长度不符"));
            }
            let path = unpacked.path().join(name);
            fs::write(&path, &bytes).map_err(|e| CoreError::io(&path, e))?;
            version.members.insert(
                name.into(),
                FileDigest {
                    size,
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                },
            );
        }
        self.stage(&version, &unpacked.path().join("mcdk.exe"))?;
        Ok(version)
    }

    // A failed copy never changes the active executable or its database pointer.
    pub fn stage(&self, version: &McdkVersion, source: &Path) -> Result<()> {
        verify_binary(source, version)?;
        let destination = self.executable(version)?;
        if destination.exists() {
            return verify_binary(&destination, version);
        }
        let versions = self.root().join("versions");
        fs::create_dir_all(&versions).map_err(|e| CoreError::io(&versions, e))?;
        let temp = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&versions)
            .map_err(|e| CoreError::io(&versions, e))?;
        let binary = temp.path().join("mcdk.exe");
        fs::copy(source, &binary).map_err(|e| CoreError::io(&binary, e))?;
        for name in version
            .members
            .keys()
            .filter(|name| name.as_str() != "mcdk.exe")
        {
            fs::copy(source.with_file_name(name), temp.path().join(name))
                .map_err(|e| CoreError::io(name, e))?;
        }
        verify_binary(&binary, version)?;
        OpenOptions::new()
            .write(true)
            .open(&binary)
            .and_then(|f| f.sync_all())
            .map_err(|e| CoreError::io(&binary, e))?;
        fs::rename(temp.path(), destination.parent().unwrap())
            .map_err(|e| CoreError::io(&destination, e))?;
        Ok(())
    }

    pub fn activate(&self, version: &McdkVersion) -> Result<()> {
        verify_binary(&self.executable(version)?, version)?;
        let mut installed = self.installed()?;
        if let Some(current) = &installed.current
            && current.validate()? >= version.validate()?
        {
            return Ok(());
        }
        installed.previous = installed.current.take();
        installed.current = Some(version.clone());
        self.write("mcdk.installed", &installed)
    }

    pub fn ensure_ready(&self, bundled_binary: &Path) -> Result<McdkVersion> {
        let mut installed = self.installed()?;
        let bundled = McdkVersion::bundled();
        if installed.current.as_ref().is_some_and(|v| {
            v.validate()
                .is_ok_and(|v| v < bundled.validate().expect("bundled manifest"))
        }) && self.stage(&bundled, bundled_binary).is_ok()
        {
            self.activate(&bundled)?;
            return Ok(bundled);
        }
        for version in [installed.current.clone(), installed.previous.clone()]
            .into_iter()
            .flatten()
        {
            if self
                .executable(&version)
                .and_then(|p| verify_binary(&p, &version))
                .is_ok()
            {
                let version = version.clone();
                if installed.current.as_ref() != Some(&version) {
                    installed.current = Some(version.clone());
                    installed.previous = None;
                    self.write("mcdk.installed", &installed)?;
                }
                return Ok(version);
            }
        }
        // A damaged managed copy must not prevent using the read-only bundled fallback.
        if self.stage(&bundled, bundled_binary).is_err() {
            verify_binary(bundled_binary, &bundled)?;
            self.write(
                "mcdk.installed",
                &InstalledVersions {
                    current: Some(bundled.clone()),
                    previous: None,
                },
            )?;
            return Ok(bundled);
        }
        self.write(
            "mcdk.installed",
            &InstalledVersions {
                current: Some(bundled.clone()),
                previous: None,
            },
        )?;
        Ok(bundled)
    }

    pub fn ready_executable(&self, bundled_binary: &Path) -> Result<(McdkVersion, PathBuf)> {
        let version = self.ensure_ready(bundled_binary)?;
        let managed = self.executable(&version)?;
        if verify_binary(&managed, &version).is_ok() {
            return Ok((version, managed));
        }
        verify_binary(bundled_binary, &version)?;
        Ok((version, bundled_binary.to_path_buf()))
    }
}

pub fn verify_binary(path: &Path, version: &McdkVersion) -> Result<()> {
    version.validate()?;
    if version.asset_name == WINDOWS_ZIP {
        if version.members.is_empty() {
            return Err(invalid("MCDK ZIP 尚未校验"));
        }
        for (name, member) in &version.members {
            let bytes = checked_bytes(&path.with_file_name(name), member.size, &member.sha256)?;
            if name == "mcdk.exe" {
                verify_pe(&bytes)?;
            }
        }
        return Ok(());
    }
    verify_pe(&checked_bytes(path, version.size, &version.sha256)?)
}

fn checked_bytes(path: &Path, size: u64, sha256: &str) -> Result<Vec<u8>> {
    let file = File::open(path).map_err(|e| CoreError::io(path, e))?;
    if file.metadata().map_err(|e| CoreError::io(path, e))?.len() != size {
        return Err(invalid("MCDK binary size mismatch"));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| CoreError::io(path, e))?;
    if bytes.len() as u64 != size
        || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(sha256)
    {
        return Err(invalid("MCDK SHA-256 verification failed"));
    }
    Ok(bytes)
}

fn verify_pe(bytes: &[u8]) -> Result<()> {
    let offset = bytes
        .get(0x3c..0x40)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let valid = offset
        .and_then(|p| p.checked_add(26).map(|end| (p, end)))
        .and_then(|(p, end)| bytes.get(p..end))
        .is_some_and(|pe| {
            pe[0..4] == *b"PE\0\0"
                && pe[4..6] == [0x64, 0x86]
                && pe[24..26] == [0x0b, 0x02]
                && pe[22] & 2 != 0
                && pe[23] & 0x20 == 0
        });
    if bytes.get(..2) != Some(b"MZ") || !valid {
        return Err(invalid("MCDK must be a Windows x64 executable"));
    }
    Ok(())
}

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidInput(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, version: &str) -> (McdkVersion, PathBuf) {
        let mut bytes = vec![0u8; 256];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c] = 64;
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&[0x64, 0x86]);
        bytes[86] = 2;
        bytes[88..90].copy_from_slice(&[0x0b, 0x02]);
        let path = root.join(format!("{version}.exe"));
        fs::write(&path, &bytes).unwrap();
        (
            McdkVersion {
                version: version.into(),
                tag: format!("v{version}"),
                asset_name: "mcdk.exe".into(),
                members: BTreeMap::new(),
                size: 256,
                sha256: format!("{:x}", Sha256::digest(bytes)),
            },
            path,
        )
    }

    #[test]
    fn stages_verified_zip_and_checks_every_installed_member() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let store = McdkStore::new(LocalIndex::open(temp.path().join("db")).unwrap());
        let _lock = store.lock("state").unwrap();
        let (previous, exe) = fixture(temp.path(), "1.0.0");
        store.stage(&previous, &exe).unwrap();
        store.activate(&previous).unwrap();
        let package = temp.path().join("download.tmp");
        let make_zip = |names: &[&str]| {
            let mut zip = zip::ZipWriter::new(File::create(&package).unwrap());
            for name in names {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&fs::read(&exe).unwrap()).unwrap();
            }
            zip.finish().unwrap();
            let bytes = fs::read(&package).unwrap();
            McdkVersion {
                version: "2.0.0".into(),
                tag: "v2.0.0".into(),
                asset_name: WINDOWS_ZIP.into(),
                size: bytes.len() as u64,
                sha256: format!("{:x}", Sha256::digest(bytes)),
                members: Default::default(),
            }
        };
        for names in [
            &MEMBERS[..2],
            &[
                "mcdk.exe",
                "../mcdev-lane-shim.dll",
                "mcdev-tracy-bridge.dll",
            ],
        ] {
            assert!(store.stage_download(make_zip(names), &package).is_err());
        }
        let candidate = make_zip(&MEMBERS);
        let bad = McdkVersion {
            sha256: "0".repeat(64),
            ..candidate.clone()
        };
        assert!(store.stage_download(bad, &package).is_err());
        assert_eq!(store.installed().unwrap().current, Some(previous.clone()));
        let installed = store.stage_download(candidate, &package).unwrap();
        store.activate(&installed).unwrap();
        fs::write(
            store
                .executable(&installed)
                .unwrap()
                .with_file_name(MEMBERS[1]),
            b"changed",
        )
        .unwrap();
        assert_eq!(store.ensure_ready(Path::new("missing")).unwrap(), previous);
    }

    #[test]
    fn validates_release_identity_and_architecture() {
        McdkVersion::bundled().validate().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let (mut version, path) = fixture(temp.path(), "1.0.0");
        verify_binary(&path, &version).unwrap();
        version.tag = "../bad".into();
        assert!(version.download_url().is_err());
        version.tag = "v1.0.0".into();
        version.sha256 = "0".repeat(64);
        assert!(verify_binary(&path, &version).is_err());
        assert!(verify_pe(&[0u8; 256]).is_err());
    }

    #[test]
    fn stages_atomically_preserves_previous_and_recovers_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let store = McdkStore::new(LocalIndex::open(temp.path().join("db")).unwrap());
        let (first, first_path) = fixture(temp.path(), "1.0.0");
        let (second, second_path) = fixture(temp.path(), "2.0.0");
        let _lock = store.lock("state").unwrap();
        assert!(matches!(store.lock("state"), Err(CoreError::Busy)));
        store.stage(&first, &first_path).unwrap();
        store.activate(&first).unwrap();
        store.stage(&second, &second_path).unwrap();
        assert_eq!(store.installed().unwrap().current, Some(first.clone()));
        store.activate(&second).unwrap();
        store.activate(&first).unwrap();
        assert_eq!(store.installed().unwrap().current, Some(second.clone()));
        fs::write(store.executable(&second).unwrap(), b"broken").unwrap();
        assert_eq!(store.ensure_ready(Path::new("missing")).unwrap(), first);
    }

    #[test]
    fn preferences_survive_old_clients_and_cancel_old_generations() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("db")).unwrap();
        let store = McdkStore::new(index.clone());
        assert!(store.automatic_allowed(0).unwrap());
        store.set_auto_update(false).unwrap();
        index
            .set_app_settings(&crate::AppSettings::default())
            .unwrap();
        assert!(!store.preferences().unwrap().auto_update);
        store.set_auto_update(true).unwrap();
        assert!(!store.automatic_allowed(0).unwrap());
        assert!(store.automatic_allowed(2).unwrap());
    }
}

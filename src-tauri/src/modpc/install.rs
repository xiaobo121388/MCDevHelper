use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
};

pub(super) const MAX_ZIP: u64 = 16 << 30;
const MAX_OUTPUT: u64 = 48 << 30;

pub(super) fn version(s: &str) -> bool {
    s.len() <= 48
        && s.split('.').count() == 4
        && s.split('.')
            .all(|v| v.parse::<u32>().is_ok_and(|n| n.to_string() == v))
}

pub(super) fn digest(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn safe_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 2048
        && s.split('/').all(|p| {
            if p.is_empty()
                || p.ends_with(['.', ' '])
                || p.chars()
                    .any(|c| c.is_control() || "<>:\"\\|?*".contains(c))
            {
                return false;
            }
            let stem = p.split('.').next().unwrap().trim_end().to_ascii_uppercase();
            !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        })
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    dirs: Vec<String>,
    md5: BTreeMap<String, String>,
}

pub(super) fn install(
    root: &Path,
    target: &str,
    raw: &[u8],
    expected: Option<&str>,
    archive: File,
    mut progress: impl FnMut(u64, u64) -> Result<(), String>,
) -> Result<PathBuf, String> {
    if !version(target)
        || expected.is_some_and(|h| !format!("{:x}", Md5::digest(raw)).eq_ignore_ascii_case(h))
    {
        return Err("版本或官方补丁清单 MD5 不匹配".into());
    }
    let dest = root.join(target);
    if fs::symlink_metadata(&dest).is_ok() {
        return Err("MCS 版本目录已存在，不会覆盖".into());
    }
    let mut manifest: Manifest =
        serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw))
            .map_err(|_| "官方补丁清单格式无效")?;
    let mut remaining = HashMap::new();
    for (path, hash) in &manifest.md5 {
        let key = path.to_lowercase();
        if !safe_path(path)
            || !digest(hash)
            || matches!(key.as_str(), "patch.json" | "current.json")
            || remaining.insert(key, (path.as_str(), hash)).is_some()
        {
            return Err("补丁清单包含无效路径或摘要".into());
        }
    }
    if !remaining.contains_key("minecraft.windows.exe")
        || remaining.len() > 150_000
        || manifest.dirs.len() > 150_000
    {
        return Err("游戏清单不完整或过大".into());
    }
    let err = |e: std::io::Error| format!("安装文件读写失败：{e}");
    let mut zip = zip::ZipArchive::new(archive).map_err(|_| "无效的游戏整包 ZIP")?;
    let size = zip
        .decompressed_size()
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0 && *n <= MAX_OUTPUT)
        .ok_or("整包解压大小超限")?;
    if zip.len() > 160_000 || fs2::available_space(root).map_err(err)? < size {
        return Err("整包条目过多或磁盘空间不足".into());
    }
    let mut prefixes = zip.file_names().filter_map(|n| {
        n.strip_suffix("Minecraft.Windows.exe")
            .filter(|p| p.is_empty() || (p.ends_with('/') && p.matches('/').count() == 1))
    });
    let prefix = prefixes.next().ok_or("整包缺少游戏程序")?.to_owned();
    if prefixes.next().is_some() {
        return Err("整包含有多个游戏目录".into());
    }
    drop(prefixes);
    let stage = tempfile::Builder::new()
        .prefix(".mcdh-modpc-")
        .tempdir_in(root)
        .map_err(err)?;
    for dir in &manifest.dirs {
        if dir.is_empty() {
            continue;
        }
        if !safe_path(dir) {
            return Err("补丁清单目录无效".into());
        }
        fs::create_dir_all(stage.path().join(dir)).map_err(err)?;
    }
    let total = remaining.len() as u64;
    let mut done = 0;
    let mut seen = HashSet::new();
    let mut buf = vec![0; 256 * 1024];
    for i in 0..zip.len() {
        progress(done, total)?;
        let mut e = zip.by_index(i).map_err(|_| "读取 ZIP 条目失败")?;
        if !safe_path(e.name().trim_end_matches('/'))
            || e.unix_mode()
                .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o040000 | 0o100000))
        {
            return Err("整包含有无效路径或特殊文件".into());
        }
        if e.is_dir() {
            continue;
        }
        let Some(rel) = e.name().strip_prefix(&prefix) else {
            continue;
        };
        let key = rel.to_lowercase();
        if !seen.insert(key.clone()) {
            return Err("整包含有重复文件".into());
        }
        let Some((name, hash)) = remaining.remove(&key) else {
            continue;
        };
        let out = stage.path().join(name);
        fs::create_dir_all(out.parent().unwrap()).map_err(err)?;
        let mut file = File::create_new(out).map_err(err)?;
        let mut md5 = Md5::new();
        let mut bytes = 0u64;
        loop {
            let n = e.read(&mut buf).map_err(err)?;
            if n == 0 {
                break;
            }
            progress(done, total)?;
            bytes += n as u64;
            if bytes > e.size() {
                return Err("ZIP 文件长度不符".into());
            }
            md5.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(err)?;
        }
        if bytes != e.size() || !format!("{:x}", md5.finalize()).eq_ignore_ascii_case(hash) {
            return Err(format!("游戏文件校验失败：{name}"));
        }
        done += 1;
    }
    if !remaining.is_empty() {
        return Err(format!("游戏整包缺少 {} 个清单文件", remaining.len()));
    }
    fs::write(stage.path().join("patch.json"), raw).map_err(err)?;
    manifest.dirs.clear();
    let mut current =
        BufWriter::new(File::create_new(stage.path().join("current.json")).map_err(err)?);
    serde_json::to_writer(&mut current, &manifest).map_err(|e| e.to_string())?;
    current.flush().map_err(err)?;
    drop(current);
    progress(done, total)?;
    if fs::symlink_metadata(&dest).is_ok() {
        return Err("安装期间 MCS 已创建目标目录，未覆盖".into());
    }
    fs::rename(stage.path(), &dest).map_err(err)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};
    fn fixture(extra: &str, contents: &[u8]) -> (File, Vec<u8>, String) {
        let mut zip = ZipWriter::new(tempfile::tempfile().unwrap());
        for (name, bytes) in [
            ("pkg/Minecraft.Windows.exe", &b"MZ"[..]),
            ("pkg/data/example", contents),
            (extra, &b"extra"[..]),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        let data = serde_json::json!({"dirs":["","data","empty"],"md5":{"Minecraft.Windows.exe":format!("{:x}",Md5::digest(b"MZ")),"data/example":format!("{:x}",Md5::digest(b"expected"))}});
        let raw = serde_json::to_vec(&data).unwrap();
        let md5 = format!("{:x}", Md5::digest(&raw));
        (zip.finish().unwrap(), raw, md5)
    }
    #[test]
    fn writes_mcs_records_after_all_hashes_match() {
        let dir = tempfile::tempdir().unwrap();
        let (zip, raw, md5) = fixture("pkg/extra.dll", b"expected");
        let dest = install(dir.path(), "3.10.0.1", &raw, Some(&md5), zip, |_, _| Ok(())).unwrap();
        assert_eq!(fs::read(dest.join("patch.json")).unwrap(), raw);
        assert!(!dest.join("extra.dll").exists());
        assert!(dest.join("empty").is_dir());
        let current: Manifest =
            serde_json::from_slice(&fs::read(dest.join("current.json")).unwrap()).unwrap();
        assert!(current.dirs.is_empty());
        assert_eq!(current.md5.len(), 2);
        let (zip, _, _) = fixture("pkg/extra.dll", b"expected");
        assert!(install(dir.path(), "3.10.0.1", &raw, Some(&md5), zip, |_, _| Ok(())).is_err());
        assert!(dest.join("current.json").exists());
    }
    #[test]
    fn corrupt_unsafe_and_cancelled_installs_never_publish() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games");
        fs::create_dir(&root).unwrap();
        for (extra, data, cancel, wrong_manifest) in [
            ("pkg/extra", &b"bad"[..], false, false),
            ("pkg/../outside", &b"expected"[..], false, false),
            ("pkg/extra", &b"expected"[..], true, false),
            ("pkg/extra", &b"expected"[..], false, true),
        ] {
            let (zip, raw, md5) = fixture(extra, data);
            assert!(
                install(
                    &root,
                    "3.9.0.1",
                    &raw,
                    Some(if wrong_manifest { "wrong" } else { &md5 }),
                    zip,
                    |_, _| if cancel { Err("cancel".into()) } else { Ok(()) }
                )
                .is_err()
            );
            assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
            assert!(!dir.path().join("outside").exists());
        }
        for bad in [
            "C:/file",
            "data/..",
            "\\server",
            "CON.txt",
            "a:b",
            "dir/COM¹.log",
            "data/trail.",
        ] {
            assert!(!safe_path(bad));
        }
    }

    #[test]
    #[ignore = "requires an explicitly supplied official CDN ZIP and matching patch.json"]
    fn real_public_package_in_isolated_mcs_root() {
        let input = PathBuf::from(
            std::env::var_os("MCDH_MODPC_QA_PACKAGE_DIR").expect("MCDH_MODPC_QA_PACKAGE_DIR"),
        );
        let v = std::env::var("MCDH_MODPC_QA_VERSION").unwrap();
        let release = super::super::catalog::Release::direct(&v).unwrap();
        let raw = fs::read(input.join("patch.json")).unwrap();
        let root = tempfile::tempdir().unwrap();
        let dest = install(
            root.path(),
            &v,
            &raw,
            release.md5.as_deref(),
            File::open(input.join("package.zip")).unwrap(),
            |_, _| Ok(()),
        )
        .unwrap();
        let target: Manifest = serde_json::from_slice(&raw).unwrap();
        let current: Manifest = serde_json::from_reader(std::io::BufReader::new(
            File::open(dest.join("current.json")).unwrap(),
        ))
        .unwrap();
        assert_eq!(target.md5, current.md5);
        assert!(current.dirs.is_empty());
        assert!(dest.join("Minecraft.Windows.exe").is_file());
        println!("Verified {v}: {} files", current.md5.len());
    }
}

pub(crate) mod catalog;
mod install;
use catalog::Release;
use md5::{Digest, Md5};
use serde::Serialize;
use std::{
    fs,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};

#[derive(Clone, Default, Serialize)]
pub(crate) struct Progress {
    active: bool,
    version: String,
    phase: String,
    done: u64,
    total: u64,
    error: Option<String>,
}
#[derive(Default)]
pub(crate) struct Jobs {
    current: Mutex<(Progress, Arc<AtomicBool>)>,
    releases: Mutex<Option<(Instant, Vec<Release>)>>,
}
impl Jobs {
    pub fn active(&self) -> bool {
        self.current.lock().unwrap().0.active
    }
    fn begin(&self, version: &str) -> Result<Arc<AtomicBool>, String> {
        let mut state = self.current.lock().unwrap();
        if state.0.active {
            return Err("已有 ModPC 安装正在进行".into());
        }
        *state = (
            Progress {
                active: true,
                version: version.into(),
                phase: "准备下载".into(),
                ..Default::default()
            },
            Arc::default(),
        );
        Ok(state.1.clone())
    }
}

#[cfg(windows)]
fn mcs_root() -> Result<PathBuf, String> {
    if let Some(p) = mcdh_core::game_installations::configured_studio_download_root() {
        if !p.is_absolute() {
            return Err("MCStudio 配置的下载目录无效".into());
        }
        return Ok(p.join("game").join("MinecraftPE_Netease"));
    }
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let drives = unsafe { GetLogicalDrives() };
    let mut roots = Vec::new();
    for i in 0..26 {
        if drives & (1 << i) == 0 {
            continue;
        }
        let drive = format!("{}:\\", char::from(b'A' + i));
        let wide = drive.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
            continue;
        }
        let p = PathBuf::from(drive)
            .join("MCStudioDownload")
            .join("game")
            .join("MinecraftPE_Netease");
        if p.is_dir() {
            roots.push(p);
        }
    }
    match roots.len() {
        1 => Ok(roots.remove(0)),
        0 => Err("未找到 MCStudio 下载目录，请先在 MCStudio 中设置下载位置。".into()),
        _ => Err("检测到多个 MCS 目录，请先在 MCStudio 中确认默认下载位置。".into()),
    }
}
#[cfg(not(windows))]
fn mcs_root() -> Result<PathBuf, String> {
    Err("MCStudio 版本管理需要 Windows".into())
}

#[derive(Serialize)]
struct LocalVersion {
    version: String,
    ready: bool,
}
#[derive(Serialize)]
pub(crate) struct Local {
    root: PathBuf,
    installed: Vec<LocalVersion>,
}
fn local(root: PathBuf) -> Result<Local, String> {
    let mut installed = Vec::new();
    match fs::read_dir(&root) {
        Ok(entries) => {
            for e in entries {
                let entry = e.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !install::version(&name) {
                    continue;
                }
                let path = entry.path();
                let ready = entry.file_type().is_ok_and(|t| t.is_dir())
                    && ["Minecraft.Windows.exe", "patch.json", "current.json"]
                        .iter()
                        .all(|s| path.join(s).is_file());
                installed.push(LocalVersion {
                    version: name,
                    ready,
                });
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("无法读取 MCS 下载目录：{e}")),
    }
    installed.sort_by_cached_key(|v| {
        std::cmp::Reverse(
            v.version
                .split('.')
                .map(|s| s.parse::<u32>().unwrap())
                .collect::<Vec<_>>(),
        )
    });
    Ok(Local { root, installed })
}
#[tauri::command]
pub(crate) async fn modpc_local() -> Result<Local, String> {
    local(mcs_root()?)
}
#[tauri::command]
pub(crate) async fn modpc_check(app: AppHandle) -> Result<Vec<Release>, String> {
    let rows = catalog::query(&app).await?;
    *app.state::<Jobs>().releases.lock().unwrap() = Some((Instant::now(), rows.clone()));
    Ok(rows)
}
#[tauri::command]
pub(crate) fn modpc_progress(state: State<'_, Jobs>) -> Progress {
    state.current.lock().unwrap().0.clone()
}
#[tauri::command]
pub(crate) fn modpc_cancel(state: State<'_, Jobs>) {
    state
        .current
        .lock()
        .unwrap()
        .1
        .store(true, Ordering::Release);
}

fn progress(app: &AppHandle, phase: &str, done: u64, total: u64) {
    let state = app.state::<Jobs>();
    let mut state = state.current.lock().unwrap();
    state.0.phase = phase.into();
    state.0.done = done;
    state.0.total = total;
}
fn check_cancel(flag: &AtomicBool) -> Result<(), String> {
    if flag.load(Ordering::Acquire) {
        Err("安装已取消".into())
    } else {
        Ok(())
    }
}

async fn run(
    app: AppHandle,
    root: PathBuf,
    release: Release,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let version = release.version.clone();
    check_cancel(&cancel)?;
    if fs::symlink_metadata(root.join(&version)).is_ok() {
        return Err("版本目录已存在，不覆盖原 MCS 安装".into());
    }
    fs::create_dir_all(&root).map_err(|e| format!("无法创建 MCS 游戏目录：{e}"))?;
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let c = catalog::client()?;
    progress(&app, "下载清单", 0, 0);
    let patch = catalog::bytes(c.get(release.patch.clone()), 32 << 20)
        .await
        .map_err(|e| {
            if release.channel == "direct" && e.contains("404") {
                "此版本没有在该公开地址发布，请核对版本号或检查官方渠道。".into()
            } else {
                e
            }
        })?;
    if release
        .md5
        .as_ref()
        .is_some_and(|h| !format!("{:x}", Md5::digest(&patch)).eq_ignore_ascii_case(h))
    {
        return Err("补丁清单 MD5 不匹配，已停止下载".into());
    }
    check_cancel(&cancel)?;
    let mut resp = catalog::response(c.get(release.zip()?)).await?;
    let size = resp.content_length().unwrap_or(0);
    if size > install::MAX_ZIP || fs2::available_space(&root).map_err(|e| e.to_string())? < size {
        return Err("整包过大或 MCS 所在磁盘空间不足".into());
    }
    let mut file = tempfile::tempfile_in(&root).map_err(|e| e.to_string())?;
    let mut done = 0u64;
    progress(&app, "下载整包", 0, size);
    {
        let mut writer = BufWriter::with_capacity(256 * 1024, &mut file);
        while let Some(chunk) = resp.chunk().await.map_err(|_| "整包下载中断，请重试")? {
            check_cancel(&cancel)?;
            done += chunk.len() as u64;
            if done > install::MAX_ZIP {
                return Err("整包大小超限".into());
            }
            writer
                .write_all(&chunk)
                .map_err(|e| format!("写入下载文件失败：{e}"))?;
            progress(&app, "下载整包", done, size);
        }
        writer.flush().map_err(|e| e.to_string())?;
    }
    if size != 0 && done != size {
        return Err("整包下载不完整".into());
    }
    check_cancel(&cancel)?;
    progress(&app, "解压并校验", 0, 0);
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = Instant::now();
        install::install(
            &root,
            &version,
            &patch,
            release.md5.as_deref(),
            file,
            |n, total| {
                check_cancel(&cancel)?;
                if last.elapsed() >= Duration::from_millis(200) || n == total {
                    progress(&app, "解压并校验", n, total);
                    last = Instant::now();
                }
                Ok(())
            },
        )
        .map(|_| ())
    })
    .await
    .map_err(|_| "安装任务异常退出")?
}

#[tauri::command]
pub(crate) async fn modpc_install(
    app: AppHandle,
    channel: String,
    version: String,
    root: PathBuf,
) -> Result<(), String> {
    if root != mcs_root()? || !install::version(&version) {
        return Err("MCS 目录或目标版本已改变，请刷新后重试".into());
    }
    let jobs = app.state::<Jobs>();
    let release = if channel == "direct" {
        Release::direct(&version)?
    } else {
        jobs.releases
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(1800))
            .and_then(|(_, rows)| {
                rows.iter()
                    .find(|r| r.channel == channel && r.version == version)
            })
            .cloned()
            .ok_or("渠道清单已过期，请重新检查更新")?
    };
    let flag = jobs.begin(&version)?;
    tauri::async_runtime::spawn(async move {
        let result = run(app.clone(), root, release, flag).await;
        let jobs = app.state::<Jobs>();
        let mut s = jobs.current.lock().unwrap();
        s.0.active = false;
        s.0.phase = if result.is_ok() {
            "安装完成"
        } else {
            "已停止"
        }
        .into();
        s.0.error = result.err();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_versions_exclude_launcher_and_distinguish_incomplete_directories() {
        let dir = tempfile::tempdir().unwrap();
        for folder in [
            "3.9.0.1",
            "3.10.0.1",
            ".mcdh-modpc-staging",
            "PCLauncher_x64",
        ] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        for name in ["Minecraft.Windows.exe", "patch.json", "current.json"] {
            fs::write(dir.path().join("3.10.0.1").join(name), []).unwrap();
        }
        let versions = local(dir.path().into()).unwrap().installed;
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, "3.10.0.1");
        assert!(versions[0].ready);
        assert!(!versions[1].ready);
        let jobs = Jobs::default();
        let flag = jobs.begin("3.9.0.1").unwrap();
        assert!(jobs.begin("3.10.0.1").is_err());
        flag.store(true, Ordering::Release);
        assert!(check_cancel(&flag).is_err());
    }
}

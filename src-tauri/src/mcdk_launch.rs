use crate::{
    CommandResult,
    mcdk_manager::{McdkManager, blocking},
};
use mcdh_core::{
    CoreError, Result,
    mcdk_session::{McdkSession, SESSION_KEY, SessionState, refresh_session},
};
use sha2::{Digest, Sha256};
use std::{ffi::OsString, fs, path::PathBuf};
use tauri::State;

enum LaunchTarget {
    Component(String),
    Blank {
        game: Option<PathBuf>,
        relative_to: Option<String>,
    },
}

#[tauri::command]
pub async fn launch_component_game(
    app: tauri::AppHandle,
    manager: State<'_, McdkManager>,
    component_id: String,
) -> CommandResult<McdkSession> {
    let manager = manager.inner().clone();
    let session =
        blocking(move || launch(&app, &manager, LaunchTarget::Component(component_id))).await;
    session.map_err(|e| e.payload())
}

#[tauri::command]
pub async fn launch_blank_game(
    app: tauri::AppHandle,
    manager: State<'_, McdkManager>,
    game_executable_path: Option<PathBuf>,
    component_id: Option<String>,
) -> CommandResult<McdkSession> {
    let manager = manager.inner().clone();
    blocking(move || {
        launch(
            &app,
            &manager,
            LaunchTarget::Blank {
                game: game_executable_path,
                relative_to: component_id,
            },
        )
    })
    .await
    .map_err(|e| e.payload())
}

fn launch(
    app: &tauri::AppHandle,
    manager: &McdkManager,
    target: LaunchTarget,
) -> Result<McdkSession> {
    let started = start_session(manager, target)?;
    manager.emit(app);
    #[cfg(windows)]
    {
        let manager = manager.clone();
        let app = app.clone();
        std::thread::spawn(move || {
            windows::wait(&started.process);
            // Keep the handle until the exit code has been persisted, even if a component operation is busy.
            loop {
                match manager.index.try_lock_mutations() {
                    Ok(_lock) => {
                        let _ = refresh_session(&manager.store);
                        manager.emit(&app);
                        break;
                    }
                    Err(CoreError::Busy) => {
                        std::thread::sleep(std::time::Duration::from_millis(200))
                    }
                    Err(_) => break,
                }
            }
        });
    }
    Ok(started.session)
}

struct StartedSession {
    session: McdkSession,
    #[cfg(windows)]
    process: std::os::windows::io::OwnedHandle,
}

struct LaunchPlan {
    directory: PathBuf,
    component_id: Option<String>,
    lane: Option<String>,
    args: Vec<OsString>,
}

fn make_plan(
    manager: &McdkManager,
    state: &SessionState,
    target: LaunchTarget,
    isolated: bool,
) -> Result<LaunchPlan> {
    if state.sessions.iter().any(|s| s.lane.is_none()) || (!isolated && !state.sessions.is_empty())
    {
        return Err(CoreError::InvalidInput(
            "请先退出未隔离的 MCDK 会话，再启动其他游戏".into(),
        ));
    }
    // The child uses the component's cwd, even when MCDH_DATA_DIR itself was relative.
    let store = manager.store.root();
    let root = std::path::absolute(&store)
        .map_err(|e| CoreError::io(&store, e))?
        .join("profiles");
    let slot = (1..)
        .map(|n| format!("mcdh-{n}"))
        .find(|name| !state.sessions.iter().any(|s| s.lane.as_ref() == Some(name)))
        .unwrap();
    let (directory, component_id, profile, config) = match target {
        LaunchTarget::Component(id) => {
            let component = manager.store.launch_target(&id)?;
            if !component.path.is_dir() {
                return Err(CoreError::NotFound(component.path));
            }
            let config_path = component.path.join(".mcdev.json");
            let fallback = !config_path
                .try_exists()
                .map_err(|e| CoreError::io(&config_path, e))?;
            let profile = root
                .join(format!("{:x}", Sha256::digest(id.as_bytes())))
                .join(&slot);
            (
                component.path,
                Some(id),
                profile,
                fallback.then(|| serde_json::json!({})),
            )
        }
        LaunchTarget::Blank { game, relative_to } => {
            if !isolated {
                return Err(CoreError::InvalidInput(
                    "空白游戏需要 MCDK 1.6.5 或更高版本".into(),
                ));
            }
            let mut config = serde_json::json!({"included_mod_dirs":[], "plugins":[], "include_debug_mod":false, "world_source_path":null, "auto_join_game":false});
            if let Some(mut path) = game.filter(|p| !p.as_os_str().is_empty()) {
                if path.is_relative() {
                    let id = relative_to.ok_or_else(|| {
                        CoreError::InvalidInput("请选择游戏程序的完整路径".into())
                    })?;
                    path = manager.store.launch_target(&id)?.path.join(path);
                }
                if !path.is_file() {
                    return Err(CoreError::NotFound(path));
                }
                config["game_executable_path"] = serde_json::json!(path);
            }
            let profile = root.join("blank").join(&slot);
            (profile.join("project"), None, profile, Some(config))
        }
    };
    if !isolated {
        return Ok(LaunchPlan {
            directory,
            component_id,
            lane: None,
            args: vec![],
        });
    }
    fs::create_dir_all(&profile).map_err(|e| CoreError::io(&profile, e))?;
    if component_id.is_none() {
        fs::create_dir_all(&directory).map_err(|e| CoreError::io(&directory, e))?;
    }
    let level = if component_id.is_some() {
        "worlds"
    } else {
        "full"
    };
    let mut args: Vec<OsString> = ["run", "--session", &slot, "--lane", level, "--lane-root"]
        .into_iter()
        .map(Into::into)
        .collect();
    args.push(profile.join("data").into_os_string());
    if component_id.is_some() {
        args.push("--hot-reload".into());
    }
    if let Some(config) = config {
        let path = profile.join("launch.json");
        fs::write(&path, config.to_string()).map_err(|e| CoreError::io(&path, e))?;
        args.extend(["--config".into(), path.into_os_string()]);
    }
    Ok(LaunchPlan {
        directory,
        component_id,
        lane: Some(slot),
        args,
    })
}

fn start_session(manager: &McdkManager, target: LaunchTarget) -> Result<StartedSession> {
    let _component_lock = manager.index.try_lock_mutations()?;
    let _state_lock = manager.store.lock("state")?;
    let mut state = refresh_session(&manager.store)?;
    let (version, executable) = manager.store.ready_executable(&manager.bundled_binary)?;
    let plan = make_plan(manager, &state, target, version.supports_lanes())?;
    #[cfg(windows)]
    {
        let pending = windows::PendingProcess::create(
            &executable,
            &plan.directory,
            &plan.args,
            plan.component_id.is_none(),
        )?;
        let identity = mcdh_core::mcdk_session::inspect_process(pending.pid)?
            .ok_or_else(|| CoreError::InvalidInput("MCDK 启动器已退出".into()))?;
        let session = McdkSession {
            component_id: plan.component_id,
            component_path: plan.directory,
            lane: plan.lane,
            executable: identity.executable,
            created_at: identity.created_at,
            pid: pending.pid,
            version: version.version,
        };
        state.sessions.push(session.clone());
        manager.store.write(SESSION_KEY, &state)?;
        let process = pending.resume()?;
        Ok(StartedSession { session, process })
    }
    #[cfg(not(windows))]
    {
        let _ = (version, executable, plan);
        Err(CoreError::InvalidInput(
            "MCDK 启动仅支持 Windows x64".into(),
        ))
    }
}

pub async fn monitor(app: tauri::AppHandle, manager: McdkManager) {
    let mut previous = None;
    loop {
        let copy = manager.clone();
        let result = blocking(move || {
            let _lock = copy.index.try_lock_mutations()?;
            refresh_session(&copy.store)
        })
        .await;
        if result.is_ok()
            && let Ok(status) = manager.status()
            && previous.as_ref() != Some(&status)
        {
            manager.emit(&app);
            previous = Some(status);
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;
    use mcdh_core::{LocalIndex, SourceKind};

    fn blank() -> LaunchTarget {
        LaunchTarget::Blank {
            game: None,
            relative_to: None,
        }
    }
    fn record(plan: &LaunchPlan) -> McdkSession {
        McdkSession {
            component_id: plan.component_id.clone(),
            component_path: plan.directory.clone(),
            lane: plan.lane.clone(),
            executable: "mcdk.exe".into(),
            version: "1.6.5".into(),
            pid: 42,
            created_at: "1".into(),
        }
    }
    fn arg<'a>(plan: &'a LaunchPlan, key: &str) -> &'a std::ffi::OsStr {
        &plan.args[plan.args.iter().position(|v| v == key).unwrap() + 1]
    }

    #[test]
    fn blank_games_need_no_component_and_never_use_component_packs_or_worlds() {
        let temp = tempfile::tempdir().unwrap();
        let manager = McdkManager::new(
            LocalIndex::open(temp.path().join("db")).unwrap(),
            "unused".into(),
        );
        let mut state = SessionState::default();
        assert!(make_plan(&manager, &state, blank(), false).is_err());
        let first = make_plan(&manager, &state, blank(), true).unwrap();
        assert!(first.component_id.is_none());
        assert!(first.directory.starts_with(manager.store.root()));
        assert_eq!(arg(&first, "--lane"), "full");
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(arg(&first, "--config")).unwrap()).unwrap();
        assert_eq!(config["included_mod_dirs"], serde_json::json!([]));
        assert_eq!(config["include_debug_mod"], false);
        assert_eq!(config["plugins"], serde_json::json!([]));
        assert!(config["world_source_path"].is_null());
        assert_eq!(config["auto_join_game"], false);
        state.sessions.push(record(&first));
        let second = make_plan(&manager, &state, blank(), true).unwrap();
        assert_ne!(arg(&first, "--session"), arg(&second, "--session"));
        assert_ne!(arg(&first, "--lane-root"), arg(&second, "--lane-root"));
        assert_ne!(first.directory, second.directory);
        state.sessions[0].lane = None;
        assert!(make_plan(&manager, &state, blank(), true).is_err());
    }

    #[test]
    fn relaunches_component_with_separate_lanes_without_writing_its_config() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("中文 & Project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("manifest.json"), br#"{"format_version":2,"header":{"name":"test","description":"test","uuid":"98917282-226d-4363-a221-195c30de7970","version":[1,0,0]},"modules":[{"type":"data","uuid":"149b6051-63ae-4275-a1d8-1715913e6d16","version":[1,0,0]}]}"#).unwrap();
        let index = LocalIndex::open(temp.path().join("db")).unwrap();
        index.add_source(SourceKind::Single, &project).unwrap();
        let id = index.component_id(&project).unwrap();
        let manager = McdkManager::new(index, "unused".into());
        let mut state = SessionState::default();
        let component = || LaunchTarget::Component(id.clone());
        let first = make_plan(&manager, &state, component(), true).unwrap();
        assert_eq!(arg(&first, "--lane"), "worlds");
        assert_eq!(fs::read(arg(&first, "--config")).unwrap(), b"{}");
        let path = project.join(".mcdev.json");
        assert!(!path.exists());
        fs::write(&path, "{ /* user config */ }").unwrap();
        state.sessions.push(record(&first));
        let second = make_plan(&manager, &state, component(), true).unwrap();
        assert_eq!(first.directory, second.directory);
        assert_ne!(arg(&first, "--lane-root"), arg(&second, "--lane-root"));
        assert!(!second.args.iter().any(|a| a == "--config"));
        assert_eq!(fs::read_to_string(path).unwrap(), "{ /* user config */ }");
        assert!(make_plan(&manager, &state, component(), false).is_err());
        fs::write(project.join("Game.exe"), b"fixture only").unwrap();
        let blank = make_plan(
            &manager,
            &state,
            LaunchTarget::Blank {
                game: Some("Game.exe".into()),
                relative_to: Some(id),
            },
            true,
        )
        .unwrap();
        let config: serde_json::Value =
            serde_json::from_slice(&fs::read(arg(&blank, "--config")).unwrap()).unwrap();
        assert!(blank.component_id.is_none());
        assert_eq!(
            PathBuf::from(config["game_executable_path"].as_str().unwrap()),
            first.directory.join("Game.exe")
        );
        assert_ne!(blank.directory, first.directory);
    }
}

#[cfg(windows)]
mod windows {
    use mcdh_core::{CoreError, Result};
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use std::path::Path;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_CONSOLE, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, INFINITE,
        PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
    };

    pub struct PendingProcess {
        process: Option<OwnedHandle>,
        thread: OwnedHandle,
        pub pid: u32,
    }

    // MCDK lets MCDEV_AUTO_JOIN override the project config. Blank games must stay at the menu.
    fn menu_environment(
        vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    ) -> Vec<u16> {
        let mut block = Vec::new();
        for (key, value) in vars {
            if key.eq_ignore_ascii_case("MCDEV_AUTO_JOIN") {
                continue;
            }
            block.extend(key.encode_wide());
            block.push(b'=' as u16);
            block.extend(value.encode_wide());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }

    impl PendingProcess {
        pub fn create(
            executable: &Path,
            directory: &Path,
            args: &[std::ffi::OsString],
            menu_only: bool,
        ) -> Result<Self> {
            let exe: Vec<u16> = executable
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect();
            let cwd: Vec<u16> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
            // Arguments are fixed switches, lane names or generated file paths, never shell text.
            let mut command = Vec::new();
            for arg in
                std::iter::once(executable.as_os_str()).chain(args.iter().map(|s| s.as_os_str()))
            {
                let units: Vec<_> = arg.encode_wide().collect();
                if units.contains(&0) || units.contains(&34) || units.last() == Some(&92) {
                    return Err(CoreError::InvalidInput("MCDK 启动路径无效".into()));
                }
                if !command.is_empty() {
                    command.push(32);
                }
                command.push(34);
                command.extend(units);
                command.push(34);
            }
            command.push(0);
            let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
            startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            let environment = menu_only.then(|| menu_environment(std::env::vars_os()));
            // Do not inherit GUI stdio handles: Windows initializes interactive handles for the new console.
            let success = unsafe {
                CreateProcessW(
                    exe.as_ptr(),
                    command.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    CREATE_NEW_CONSOLE | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                    environment
                        .as_ref()
                        .map_or(std::ptr::null(), |block| block.as_ptr().cast()),
                    cwd.as_ptr(),
                    &startup,
                    &mut info,
                )
            };
            if success == 0 {
                return Err(CoreError::io(executable, std::io::Error::last_os_error()));
            }
            Ok(Self {
                process: Some(unsafe { OwnedHandle::from_raw_handle(info.hProcess) }),
                thread: unsafe { OwnedHandle::from_raw_handle(info.hThread) },
                pid: info.dwProcessId,
            })
        }

        pub fn resume(mut self) -> Result<OwnedHandle> {
            if unsafe { ResumeThread(self.thread.as_raw_handle()) } == u32::MAX {
                return Err(CoreError::io(
                    "MCDK process",
                    std::io::Error::last_os_error(),
                ));
            }
            Ok(self.process.take().expect("pending process handle"))
        }
    }

    impl Drop for PendingProcess {
        fn drop(&mut self) {
            // Only roll back a not-yet-started launcher if recording or resuming failed.
            if let Some(process) = &self.process {
                unsafe {
                    TerminateProcess(process.as_raw_handle(), 1);
                    WaitForSingleObject(process.as_raw_handle(), INFINITE);
                }
            }
        }
    }

    pub fn wait(process: &OwnedHandle) {
        unsafe {
            WaitForSingleObject(process.as_raw_handle(), INFINITE);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn blank_environment_drops_auto_join_override_and_preserves_other_values() {
            let vars = [
                ("McDev_Auto_Join".into(), "true".into()),
                ("Path".into(), "D:/工具".into()),
            ];
            assert_eq!(
                menu_environment(vars.into_iter()),
                "Path=D:/工具\0\0".encode_utf16().collect::<Vec<_>>()
            );
            assert_eq!(menu_environment(std::iter::empty()), vec![0, 0]);
        }

        #[test]
        fn reports_missing_executable_without_creating_process() {
            let temp = tempfile::tempdir().unwrap();
            assert!(
                PendingProcess::create(&temp.path().join("missing.exe"), temp.path(), &[], false)
                    .is_err()
            );
        }

        #[test]
        #[ignore = "opens an isolated interactive console; requires rustc"]
        fn interactive_console_handles_unicode_cwd_and_survives_handle_release() {
            use mcdh_core::mcdk_session::inspect_process;
            use std::{
                fs,
                process::Command,
                time::{Duration, Instant},
            };
            let temp = tempfile::tempdir().unwrap();
            let cwd = temp.path().join("中文 目录 & (probe) % !");
            fs::create_dir(&cwd).unwrap();
            let exe = cwd.join("launch probe.exe");
            let fixture =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launch_probe.rs");
            assert!(
                Command::new("rustc")
                    .arg("--edition=2024")
                    .arg(fixture)
                    .arg("-o")
                    .arg(&exe)
                    .status()
                    .unwrap()
                    .success()
            );
            let pending = PendingProcess::create(&exe, &cwd, &[], false).unwrap();
            let pid = pending.pid;
            let process = pending.resume().unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !cwd.join("probe-state.txt").is_file() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            let content = fs::read_to_string(cwd.join("probe-state.txt")).unwrap();
            assert!(content.ends_with("\ntrue\ntrue"), "{content}");
            assert!(content.starts_with(&cwd.to_string_lossy().to_string()));
            drop(process);
            assert!(inspect_process(pid).unwrap().unwrap().exit_code.is_none());
            // Retain a query handle so Windows keeps the exit code available after the probe exits.
            let handle = unsafe {
                OwnedHandle::from_raw_handle(windows_sys::Win32::System::Threading::OpenProcess(
                    windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION
                        | windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE,
                    0,
                    pid,
                ))
            };
            fs::write(cwd.join("probe-stop"), "stop").unwrap();
            wait(&handle);
            assert_eq!(inspect_process(pid).unwrap().unwrap().exit_code, Some(7));
        }
    }
}

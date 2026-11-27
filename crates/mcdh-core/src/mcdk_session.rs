//! Persistent process identities shared by desktop launches and component mutations.

use crate::{CoreError, LocalIndex, Result, mcdk::McdkStore};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SESSION_KEY: &str = "mcdk.session";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McdkSession {
    pub component_id: Option<String>,
    #[serde(default)]
    pub lane: Option<String>,
    pub component_path: PathBuf,
    pub executable: PathBuf,
    pub version: String,
    pub pid: u32,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McdkExit {
    pub id: String,
    pub component_id: Option<String>,
    pub exit_code: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default, alias = "session", deserialize_with = "read_sessions")]
    pub sessions: Vec<McdkSession>,
    pub last_exit: Option<McdkExit>,
}

fn read_sessions<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<McdkSession>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Multiple(Vec<McdkSession>),
        Legacy(Option<McdkSession>),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Multiple(sessions) => sessions,
        Stored::Legacy(session) => session.into_iter().collect(),
    })
}

pub struct ProcessSnapshot {
    pub executable: PathBuf,
    pub created_at: String,
    pub exit_code: Option<u32>,
}

pub fn same_path(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .trim_end_matches('\\')
        .to_lowercase()
}

pub fn matches_process(session: &McdkSession, process: &ProcessSnapshot) -> bool {
    session.created_at == process.created_at
        && (same_path(&session.executable, &process.executable)
            || (process.exit_code.is_some() && process.executable.as_os_str().is_empty()))
}

// The component mutation lock serializes refresh, launch, and protected file changes.
pub fn refresh_session(store: &McdkStore) -> Result<SessionState> {
    let mut state: SessionState = store.read(SESSION_KEY)?;
    let before = state.sessions.len();
    let mut live = Vec::with_capacity(before);
    for session in state.sessions.drain(..) {
        let process = inspect_process(session.pid)?;
        let matching = process.as_ref().filter(|p| matches_process(&session, p));
        if matching.is_some_and(|p| p.exit_code.is_none()) {
            live.push(session);
            continue;
        }
        state.last_exit = Some(McdkExit {
            id: format!("{}:{}", session.pid, session.created_at),
            component_id: session.component_id.clone(),
            exit_code: matching.and_then(|p| p.exit_code),
        });
    }
    state.sessions = live;
    if before != state.sessions.len() {
        store.write(SESSION_KEY, &state)?;
    }
    Ok(state)
}

pub fn assert_component_idle(index: &LocalIndex, path: &Path) -> Result<()> {
    let state = refresh_session(&McdkStore::new(index.clone()))?;
    if state.sessions.iter().all(|s| s.component_id.is_none()) {
        return Ok(());
    }
    let target = path_key(&crate::path_utils::canonicalize(path)?);
    for session in state.sessions.iter().filter(|s| s.component_id.is_some()) {
        let running = path_key(&session.component_path);
        if target == running
            || target.starts_with(&(running.clone() + "\\"))
            || running.starts_with(&(target.clone() + "\\"))
        {
            return Err(CoreError::InvalidInput(
                "组件正在 MCDK 中运行，请先退出游戏再修改或移动组件".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn inspect_process(pid: u32) -> Result<Option<ProcessSnapshot>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
    };
    let fail = || CoreError::io("MCDK process", std::io::Error::last_os_error());
    // Each handle is owned locally; inspecting a process never terminates it.
    unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if raw.is_null() {
            if std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_INVALID_PARAMETER as i32)
            {
                return Ok(None);
            }
            return Err(fail());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let raw = handle.as_raw_handle();
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        let mut times = [FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        }; 4];
        let [created, exited, kernel, user] = &mut times;
        if GetProcessTimes(raw, created, exited, kernel, user) == 0 {
            return Err(fail());
        }
        let exit_code = match WaitForSingleObject(raw, 0) {
            WAIT_TIMEOUT => None,
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if GetExitCodeProcess(raw, &mut code) == 0 {
                    return Err(fail());
                }
                Some(code)
            }
            _ => return Err(fail()),
        };
        // Windows can no longer return an image path for an exited process (ERROR_GEN_FAILURE).
        // Its retained handle and creation time still identify the exit record without PID reuse.
        let executable = if QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut length) != 0
        {
            PathBuf::from(String::from_utf16_lossy(&path[..length as usize]))
        } else if exit_code.is_some() {
            PathBuf::new()
        } else {
            return Err(fail());
        };
        Ok(Some(ProcessSnapshot {
            executable,
            created_at: (((times[0].dwHighDateTime as u64) << 32) | times[0].dwLowDateTime as u64)
                .to_string(),
            exit_code,
        }))
    }
}

#[cfg(not(windows))]
pub fn inspect_process(_pid: u32) -> Result<Option<ProcessSnapshot>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_extra_metadata_preserves_session_identity() {
        let session: McdkSession = serde_json::from_value(serde_json::json!({
            "component_id":"project", "component_path":"D:/Project",
            "executable":"D:/Tools/host.exe", "version":"1.6.1", "pid":42,
            "created_at":"100", "mode":"editor", "launch_directory":"D:/OwnedProfile"
        }))
        .unwrap();
        assert_eq!(session.component_id.as_deref(), Some("project"));
        assert_eq!(session.pid, 42);
        assert_eq!(session.executable, PathBuf::from("D:/Tools/host.exe"));
        assert!(matches_process(
            &session,
            &ProcessSnapshot {
                executable: session.executable.clone(),
                created_at: "100".into(),
                exit_code: None,
            }
        ));
    }

    #[test]
    fn rejects_reused_pids_and_different_executables() {
        let session = McdkSession {
            component_id: Some("id".into()),
            lane: None,
            component_path: "D:/Project".into(),
            executable: "D:/Tools/mcdk.exe".into(),
            version: "1.6.1".into(),
            pid: 10,
            created_at: "100".into(),
        };
        let mut snapshot = ProcessSnapshot {
            executable: "d:\\tools\\MCDK.exe".into(),
            created_at: "100".into(),
            exit_code: None,
        };
        assert!(matches_process(&session, &snapshot));
        snapshot.created_at = "101".into();
        assert!(!matches_process(&session, &snapshot));
        snapshot.created_at = "100".into();
        snapshot.executable = "D:/Other/mcdk.exe".into();
        assert!(!matches_process(&session, &snapshot));
    }

    #[test]
    #[cfg(windows)]
    fn recovers_live_session_and_blocks_mutations_across_instances() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("db")).unwrap();
        let store = McdkStore::new(index.clone());
        let process = inspect_process(std::process::id()).unwrap().unwrap();
        let session = McdkSession {
            component_id: Some("running".into()),
            lane: None,
            component_path: temp.path().to_path_buf(),
            executable: process.executable,
            created_at: process.created_at,
            pid: std::process::id(),
            version: "1.6.1".into(),
        };
        store
            .write(
                SESSION_KEY,
                &serde_json::json!({"session":session, "last_exit":null}),
            )
            .unwrap();
        let other = McdkStore::new(LocalIndex::open(temp.path().join("db")).unwrap());
        assert_eq!(
            refresh_session(&other).unwrap().sessions,
            vec![session.clone()]
        );
        assert!(assert_component_idle(&index, temp.path()).is_err());
        let mut state: SessionState = store.read(SESSION_KEY).unwrap();
        let blank = McdkSession {
            component_id: None,
            lane: Some("blank".into()),
            ..session.clone()
        };
        state.sessions.push(blank.clone());
        state.sessions.push(session);
        state.sessions[0].created_at = "reused".into();
        store.write(SESSION_KEY, &state).unwrap();
        assert!(assert_component_idle(&index, temp.path()).is_err());
        let mut state = refresh_session(&other).unwrap();
        assert_eq!(state.sessions.len(), 2);
        state.sessions[1].created_at = "ended".into();
        store.write(SESSION_KEY, &state).unwrap();
        assert_component_idle(&index, temp.path()).unwrap();
        assert_eq!(refresh_session(&other).unwrap().sessions, vec![blank]);
    }
}

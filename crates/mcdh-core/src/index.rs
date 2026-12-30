use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use directories::BaseDirs;
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::json::parse_jsonc;
use crate::path_utils::canonicalize;
use crate::{AppSettings, CoreError, Result, SourceKind, SourceRecord};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sources (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('mcs_auto', 'single', 'library')),
    path TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS component_metadata (
    id TEXT PRIMARY KEY NOT NULL,
    path TEXT NOT NULL UNIQUE,
    tags_json TEXT NOT NULL DEFAULT '[]'
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
"#;

static PROCESS_LOCKS: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct LocalIndex {
    db_path: PathBuf,
    lock_path: PathBuf,
}

impl LocalIndex {
    pub fn open_default() -> Result<Self> {
        if let Some(directory) = std::env::var_os("MCDH_DATA_DIR") {
            return Self::open(PathBuf::from(directory).join("mcdh.db"));
        }
        let base = BaseDirs::new()
            .ok_or_else(|| CoreError::InvalidInput("无法定位本机应用数据目录".into()))?;
        Self::open(base.data_local_dir().join("MCDH").join("mcdh.db"))
    }

    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let db_path = path.into();
        let parent = db_path
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("索引路径没有父目录".into()))?;
        fs::create_dir_all(parent).map_err(|error| CoreError::io(parent, error))?;
        let lock_path = parent.join("mutation.lock");
        let index = Self { db_path, lock_path };
        index.connection()?.execute_batch(SCHEMA)?;
        index.migrate_sources_schema()?;
        Ok(index)
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    fn connection(&self) -> Result<Connection> {
        let connection = Connection::open(&self.db_path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        Ok(connection)
    }

    pub(crate) fn component_index(&self) -> Result<ComponentIndex> {
        self.connection().map(ComponentIndex)
    }

    pub fn try_lock_mutations(&self) -> Result<MutationGuard> {
        let process_locks = PROCESS_LOCKS.get_or_init(Mutex::default);
        {
            let mut locked_paths = process_locks
                .lock()
                .expect("mutation lock registry poisoned");
            if !locked_paths.insert(self.lock_path.clone()) {
                return Err(CoreError::Busy);
            }
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.lock_path)
            .map_err(|error| {
                release_process_lock(&self.lock_path);
                CoreError::io(&self.lock_path, error)
            })?;
        file.try_lock_exclusive().map_err(|error| {
            release_process_lock(&self.lock_path);
            if error.kind() == std::io::ErrorKind::WouldBlock {
                CoreError::Busy
            } else {
                CoreError::io(&self.lock_path, error)
            }
        })?;
        Ok(MutationGuard {
            file,
            lock_path: self.lock_path.clone(),
        })
    }

    pub fn add_source(&self, kind: SourceKind, path: impl AsRef<Path>) -> Result<SourceRecord> {
        let path = normalize_existing_path(path.as_ref())?;
        let path_text = path.to_string_lossy().into_owned();
        let kind_text = source_kind_text(kind);
        let connection = self.connection()?;
        let existing = connection
            .query_row(
                "SELECT id, kind, path FROM sources WHERE path = ?1",
                [&path_text],
                source_from_row,
            )
            .optional()?;
        if let Some(source) = existing {
            return Ok(source);
        }
        let id = Uuid::new_v4().to_string();
        connection.execute(
            "INSERT INTO sources (id, kind, path) VALUES (?1, ?2, ?3)",
            params![id, kind_text, path_text],
        )?;
        Ok(SourceRecord { id, kind, path })
    }

    pub fn list_sources(&self) -> Result<Vec<SourceRecord>> {
        self.component_index()?.list_sources()
    }

    pub fn list_sources_by_kind(&self, kind: SourceKind) -> Result<Vec<SourceRecord>> {
        Ok(self
            .list_sources()?
            .into_iter()
            .filter(|source| source.kind == kind)
            .collect())
    }

    pub fn remove_source(&self, id: &str) -> Result<bool> {
        let changed = self
            .connection()?
            .execute("DELETE FROM sources WHERE id = ?1", [id])?;
        Ok(changed > 0)
    }

    pub fn component_id(&self, path: impl AsRef<Path>) -> Result<String> {
        self.component_index()?
            .component_id(&normalize_path(path.as_ref())?)
    }

    pub fn component_path(&self, id: &str) -> Result<Option<PathBuf>> {
        self.component_index()?.component_path(id)
    }

    pub(crate) fn component_export_source(&self, root: &Path) -> Result<Option<PathBuf>> {
        self.component_index()?
            .component_export_source(&normalize_path(root)?)
    }

    pub(crate) fn store_component_export_source(&self, id: &str, relative: &Path) -> Result<()> {
        let text = serde_json::to_string(relative)
            .map_err(|error| CoreError::json("component_export_source", error))?;
        self.set_setting(&format!("component_export_source:{id}"), &text)
    }

    pub fn tags(&self, path: impl AsRef<Path>) -> Result<Vec<String>> {
        self.component_index()?
            .tags(&normalize_path(path.as_ref())?)
    }

    pub fn set_tags(&self, path: impl AsRef<Path>, tags: &[String]) -> Result<String> {
        let path = normalize_path(path.as_ref())?;
        let id = self.component_id(&path)?;
        let tags = normalize_tags(tags);
        let tags_json = serde_json::to_string(&tags).expect("string lists always serialize");
        self.connection()?.execute(
            "UPDATE component_metadata SET tags_json = ?1 WHERE id = ?2",
            params![tags_json, id],
        )?;
        Ok(id)
    }

    pub fn move_component_metadata(
        &self,
        old_path: impl AsRef<Path>,
        new_path: impl AsRef<Path>,
    ) -> Result<bool> {
        let old_path = normalize_path(old_path.as_ref())?;
        let new_path = normalize_path(new_path.as_ref())?;
        let changed = self.connection()?.execute(
            "UPDATE component_metadata SET path = ?1 WHERE path = ?2",
            params![new_path.to_string_lossy(), old_path.to_string_lossy()],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_component_metadata(&self, path: impl AsRef<Path>) -> Result<bool> {
        let path = normalize_path(path.as_ref())?;
        let changed = self.connection()?.execute(
            "DELETE FROM component_metadata WHERE path = ?1",
            [path.to_string_lossy().as_ref()],
        )?;
        Ok(changed > 0)
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .connection()?
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.connection()?.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn app_settings(&self) -> Result<AppSettings> {
        let Some(value) = self.setting("app_settings")? else {
            return Ok(AppSettings::default());
        };
        parse_jsonc(&value, "app_settings")
    }

    pub fn set_app_settings(&self, settings: &AppSettings) -> Result<AppSettings> {
        let mut normalized = settings.clone();
        normalized.developer_nickname = normalized.developer_nickname.trim().to_owned();
        normalized.developer_account = normalized.developer_account.trim().to_owned();
        normalized.developer_user_id = normalized.developer_user_id.trim().to_owned();
        if normalized.developer_nickname.is_empty() {
            normalized.developer_nickname = "MCDH".into();
        }
        if normalized.developer_account.is_empty() {
            normalized.developer_account = "mcdh@local.invalid".into();
        }
        if normalized.developer_user_id.is_empty() {
            normalized.developer_user_id = "0".into();
        }
        if let Some(destination) = &normalized.default_destination {
            let destination = normalize_existing_path(destination)?;
            if !destination.is_dir() {
                return Err(CoreError::InvalidInput("默认生成位置必须是一个目录".into()));
            }
            normalized.default_destination = Some(destination);
        }
        if let Some(path) = &normalized.quick_export.destination {
            let path = normalize_existing_path(path)?;
            if !path.is_dir() {
                return Err(CoreError::InvalidInput("一键导出位置必须是一个目录".into()));
            }
            normalized.quick_export.destination = Some(path);
        }
        normalized.quick_export.custom_profile_id = normalized
            .quick_export
            .custom_profile_id
            .filter(|id| !id.trim().is_empty())
            .map(|id| id.trim().to_owned());
        let value = serde_json::to_string(&normalized)
            .map_err(|error| CoreError::json("app_settings", error))?;
        self.set_setting("app_settings", &value)?;
        Ok(normalized)
    }

    fn migrate_sources_schema(&self) -> Result<()> {
        let mut connection = self.connection()?;
        let schema: Option<String> = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'sources'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if schema
            .as_deref()
            .is_some_and(|sql| sql.contains("mcs_auto"))
        {
            return Ok(());
        }
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "ALTER TABLE sources RENAME TO sources_legacy;
             CREATE TABLE sources (
                 id TEXT PRIMARY KEY NOT NULL,
                 kind TEXT NOT NULL CHECK(kind IN ('mcs_auto', 'single', 'library')),
                 path TEXT NOT NULL UNIQUE
             );
             INSERT INTO sources (id, kind, path)
                 SELECT id, kind, path FROM sources_legacy;
             DROP TABLE sources_legacy;",
        )?;
        transaction.commit()?;
        Ok(())
    }
}

/// One connection per scan. Paths passed here are already normalized by the caller.
pub(crate) struct ComponentIndex(Connection);

impl ComponentIndex {
    pub(crate) fn list_sources(&self) -> Result<Vec<SourceRecord>> {
        let mut statement = self
            .0
            .prepare("SELECT id, kind, path FROM sources ORDER BY path COLLATE NOCASE")?;
        let sources = statement
            .query_map([], source_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(sources)
    }

    pub(crate) fn component_id(&self, path: &Path) -> Result<String> {
        let key = path.to_string_lossy();
        let mut lookup = self
            .0
            .prepare_cached("SELECT id FROM component_metadata WHERE path = ?1")?;
        let mut find = || lookup.query_row([key.as_ref()], |row| row.get(0));
        if let Some(id) = find().optional()? {
            return Ok(id);
        }
        let id = Uuid::new_v4().to_string();
        let inserted = self.0.prepare_cached(
            "INSERT INTO component_metadata (id, path) VALUES (?1, ?2) ON CONFLICT(path) DO NOTHING",
        )?.execute(params![id, key])?;
        // A concurrent refresh may have registered the same path first.
        if inserted == 0 {
            return Ok(find()?);
        }
        Ok(id)
    }

    pub(crate) fn component_path(&self, id: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .0
            .query_row(
                "SELECT path FROM component_metadata WHERE id = ?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from))
    }

    pub(crate) fn component_export_source(&self, root: &Path) -> Result<Option<PathBuf>> {
        let text: Option<String> = self
            .0
            .prepare_cached(
                "SELECT settings.value FROM settings JOIN component_metadata
                 ON settings.key = 'component_export_source:' || component_metadata.id
                 WHERE component_metadata.path = ?1",
            )?
            .query_row([root.to_string_lossy().as_ref()], |row| row.get(0))
            .optional()?;
        let Some(text) = text else {
            return Ok(None);
        };
        let relative: PathBuf = parse_jsonc(&text, "component_export_source")?;
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(CoreError::InvalidInput(
                "包体位置必须为项目内的相对目录".into(),
            ));
        }
        Ok(Some(root.join(relative)))
    }

    pub(crate) fn tags(&self, path: &Path) -> Result<Vec<String>> {
        let tags_json: Option<String> = self
            .0
            .prepare_cached("SELECT tags_json FROM component_metadata WHERE path = ?1")?
            .query_row([path.to_string_lossy().as_ref()], |row| row.get(0))
            .optional()?;
        tags_json
            .map(|value| parse_jsonc(&value, path))
            .unwrap_or_else(|| Ok(Vec::new()))
    }
}

pub struct MutationGuard {
    file: File,
    lock_path: PathBuf,
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
        release_process_lock(&self.lock_path);
    }
}

fn release_process_lock(path: &Path) {
    if let Some(locks) = PROCESS_LOCKS.get() {
        locks
            .lock()
            .expect("mutation lock registry poisoned")
            .remove(path);
    }
}

fn source_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SourceRecord> {
    let kind: String = row.get(1)?;
    Ok(SourceRecord {
        id: row.get(0)?,
        kind: match kind.as_str() {
            "single" => SourceKind::Single,
            "library" => SourceKind::Library,
            _ => SourceKind::McsAuto,
        },
        path: PathBuf::from(row.get::<_, String>(2)?),
    })
}

fn source_kind_text(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::McsAuto => "mcs_auto",
        SourceKind::Single => "single",
        SourceKind::Library => "library",
    }
}

fn normalize_existing_path(path: &Path) -> Result<PathBuf> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    canonicalize(path)
}

fn normalize_path(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        normalize_existing_path(path)
    } else if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|error| CoreError::io(path, error))
    }
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut normalized = tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    normalized.sort_by_key(|tag| tag.to_lowercase());
    normalized.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_sources_and_component_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let component = temp.path().join("组件一");
        fs::create_dir(&component).unwrap();
        let index = LocalIndex::open(temp.path().join("mcdh.db")).unwrap();

        let source = index.add_source(SourceKind::Single, &component).unwrap();
        assert_eq!(source.kind, SourceKind::Single);
        assert_eq!(index.list_sources().unwrap(), vec![source]);

        let first_id = index.component_id(&component).unwrap();
        let second_id = index.component_id(&component).unwrap();
        assert_eq!(first_id, second_id);
        assert_eq!(
            index.component_path(&first_id).unwrap().as_deref(),
            Some(normalize_path(&component).unwrap().as_path())
        );

        index
            .set_tags(&component, &[" 开发 ".into(), "测试".into(), "开发".into()])
            .unwrap();
        assert_eq!(index.tags(&component).unwrap(), vec!["开发", "测试"]);
    }

    #[test]
    fn mutation_lock_is_exclusive() {
        let temp = tempfile::tempdir().unwrap();
        let first = LocalIndex::open(temp.path().join("mcdh.db")).unwrap();
        let second = LocalIndex::open(temp.path().join("mcdh.db")).unwrap();
        let guard = first.try_lock_mutations().unwrap();
        assert!(matches!(second.try_lock_mutations(), Err(CoreError::Busy)));
        drop(guard);
        second.try_lock_mutations().unwrap();
    }

    #[test]
    fn stores_mcs_sources_and_application_settings() {
        let temp = tempfile::tempdir().unwrap();
        let mcs_category = temp.path().join("work/account/Cpp/AddOn");
        let default_destination = temp.path().join("library");
        fs::create_dir_all(&mcs_category).unwrap();
        fs::create_dir_all(&default_destination).unwrap();
        let index = LocalIndex::open(temp.path().join("state/mcdh.db")).unwrap();

        let source = index
            .add_source(SourceKind::McsAuto, &mcs_category)
            .unwrap();
        assert_eq!(source.kind, SourceKind::McsAuto);
        assert_eq!(
            index.list_sources_by_kind(SourceKind::McsAuto).unwrap(),
            vec![source]
        );

        let saved = index
            .set_app_settings(&AppSettings {
                developer_nickname: " 开发者 ".into(),
                developer_account: " dev@example.invalid ".into(),
                developer_user_id: " 42 ".into(),
                default_destination: Some(default_destination.clone()),
                theme: crate::ThemePreference::Dark,
                color_preset: crate::ColorPreset::Graphite,
                quick_export: crate::QuickExportSettings::default(),
            })
            .unwrap();
        assert_eq!(saved.developer_nickname, "开发者");
        assert_eq!(
            saved.default_destination.as_deref(),
            Some(default_destination.as_path())
        );
        assert_eq!(index.app_settings().unwrap(), saved);
        assert_eq!(saved.color_preset, crate::ColorPreset::Graphite);

        index
            .set_setting(
                "app_settings",
                r#"{
                    // typed settings use the shared JSONC parser
                    "developer_nickname": "JSONC 开发者",
                    "theme": "light",
                }"#,
            )
            .unwrap();
        let jsonc_settings = index.app_settings().unwrap();
        assert_eq!(jsonc_settings.developer_nickname, "JSONC 开发者");
        assert_eq!(jsonc_settings.theme, crate::ThemePreference::Light);
        assert_eq!(jsonc_settings.color_preset, crate::ColorPreset::Fluent);
    }

    #[test]
    fn persists_all_color_presets_and_rejects_unknown_presets() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("mcdh.db");
        let index = LocalIndex::open(&path).unwrap();
        for preset in [
            "fluent", "cupertino", "graphite", "violet", "rose", "amber", "cyan", "coral",
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "theme": "dark", "color_preset": preset
            }))
            .unwrap();
            index.set_app_settings(&settings).unwrap();
            assert_eq!(
                LocalIndex::open(&path).unwrap().app_settings().unwrap(),
                settings
            );
        }
        assert!(serde_json::from_str::<AppSettings>(r#"{"color_preset":"invalid"}"#).is_err());
    }

    #[test]
    fn quick_export_defaults_migrate_and_custom_options_persist() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("db");
        let index = LocalIndex::open(&database).unwrap();
        index
            .set_setting("app_settings", r#"{"theme":"dark"}"#)
            .unwrap();
        let mut settings = index.app_settings().unwrap();
        assert_eq!(settings.quick_export, crate::QuickExportSettings::default());
        let partial: AppSettings =
            serde_json::from_str(r#"{"quick_export":{"regenerate_uuids":false}}"#).unwrap();
        assert!(!partial.quick_export.regenerate_uuids);
        assert!(partial.quick_export.bump_version);
        settings.quick_export.destination = Some(temp.path().to_path_buf());
        settings.quick_export.custom_profile_id = Some(" selected-profile ".into());
        settings.quick_export.regenerate_uuids = false;
        settings.quick_export.bump_version = false;
        settings.quick_export.version_part = crate::VersionPart::Major;
        settings.quick_export.content_mode = crate::ContentMode::Full;
        settings.quick_export.conflict_policy = crate::ExportConflictPolicy::Error;
        let saved = index.set_app_settings(&settings).unwrap();
        assert_eq!(
            saved.quick_export.custom_profile_id.as_deref(),
            Some("selected-profile")
        );
        assert_eq!(
            LocalIndex::open(database).unwrap().app_settings().unwrap(),
            saved
        );
        let file = temp.path().join("file.txt");
        fs::write(&file, b"not a directory").unwrap();
        settings.quick_export.destination = Some(file);
        assert!(index.set_app_settings(&settings).is_err());
        assert_eq!(index.app_settings().unwrap(), saved);
        settings.quick_export.destination = Some(temp.path().join("missing"));
        assert!(index.set_app_settings(&settings).is_err());
        assert_eq!(index.app_settings().unwrap(), saved);
        settings.quick_export.destination = None;
        settings.quick_export.custom_profile_id = Some("  ".into());
        assert!(
            index
                .set_app_settings(&settings)
                .unwrap()
                .quick_export
                .custom_profile_id
                .is_none()
        );
    }

    #[test]
    fn migrates_the_original_source_constraint() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("state/mcdh.db");
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE sources (
                    id TEXT PRIMARY KEY NOT NULL,
                    kind TEXT NOT NULL CHECK(kind IN ('single', 'library')),
                    path TEXT NOT NULL UNIQUE
                );",
            )
            .unwrap();
        drop(connection);

        let mcs = temp.path().join("work/account/Cpp/AddOn");
        fs::create_dir_all(&mcs).unwrap();
        let index = LocalIndex::open(database).unwrap();
        assert_eq!(
            index.add_source(SourceKind::McsAuto, mcs).unwrap().kind,
            SourceKind::McsAuto
        );
    }
}

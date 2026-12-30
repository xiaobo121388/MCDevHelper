use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use serde_json::Value;
use uuid::Uuid;
use walkdir::WalkDir;

use crate::index::ComponentIndex;
use crate::json::parse_jsonc;
use crate::metadata::{metadata_path, read_component_metadata};
use crate::path_utils::canonicalize;
use crate::{
    ComponentKind, ComponentOrigin, ComponentSummary, CoreError, DiscoveryResult, DiscoveryWarning,
    LocalIndex, ManifestSummary, McsInfo, Result, SourceKind, SourceRecord,
};

const MCS_CATEGORIES: [(&str, ComponentKind, i64); 4] = [
    ("AddOn", ComponentKind::Addon, 7),
    ("Map", ComponentKind::Map, 1),
    ("Material", ComponentKind::Material, 3),
    ("Light", ComponentKind::Material, 4),
];

#[derive(Debug, Clone)]
pub struct DiscoveryService {
    index: LocalIndex,
}

impl DiscoveryService {
    pub fn new(index: LocalIndex) -> Self {
        Self { index }
    }

    pub fn refresh(&self) -> Result<DiscoveryResult> {
        self.refresh_metadata().map(with_sizes)
    }

    /// Discover and validate components without enumerating files for their sizes.
    pub fn refresh_metadata(&self) -> Result<DiscoveryResult> {
        self.ensure_initial_mcs_sources()?;
        self.refresh_internal(None)
    }

    pub fn refresh_with_mcs_work_roots(&self, work_roots: &[PathBuf]) -> Result<DiscoveryResult> {
        self.refresh_internal(Some(work_roots)).map(with_sizes)
    }

    pub fn rescan_mcs_sources(&self) -> Result<Vec<SourceRecord>> {
        if std::env::var_os("MCDH_DISABLE_MCS_SCAN").is_none() {
            for path in discover_mcs_category_paths(&automatic_mcs_work_roots()) {
                self.index.add_source(SourceKind::McsAuto, path)?;
            }
        }
        self.index.set_setting("mcs_initial_scan_done", "true")?;
        self.index.list_sources_by_kind(SourceKind::McsAuto)
    }

    pub fn add_mcs_source_path(&self, path: &Path) -> Result<Vec<SourceRecord>> {
        let categories = expand_mcs_source_path(path)?;
        for category in categories {
            self.index.add_source(SourceKind::McsAuto, category)?;
        }
        self.index.set_setting("mcs_initial_scan_done", "true")?;
        self.index.list_sources_by_kind(SourceKind::McsAuto)
    }

    fn ensure_initial_mcs_sources(&self) -> Result<()> {
        if std::env::var_os("MCDH_DISABLE_MCS_SCAN").is_some()
            || self.index.setting("mcs_initial_scan_done")?.is_some()
        {
            return Ok(());
        }
        if self
            .index
            .list_sources_by_kind(SourceKind::McsAuto)?
            .is_empty()
        {
            self.rescan_mcs_sources()?;
        } else {
            self.index.set_setting("mcs_initial_scan_done", "true")?;
        }
        Ok(())
    }

    fn refresh_internal(&self, work_roots: Option<&[PathBuf]>) -> Result<DiscoveryResult> {
        let scanner = self.scanner()?;
        let mut components = Vec::new();
        let mut sources = Vec::new();
        let mut warnings = Vec::new();
        let mut visited = HashSet::new();

        if let Some(work_roots) = work_roots {
            scanner.scan_mcs(
                work_roots,
                &mut components,
                &mut sources,
                &mut warnings,
                &mut visited,
            );
        }

        for source in scanner.index.list_sources()? {
            sources.push(source.clone());
            match source.kind {
                SourceKind::Single => scanner.inspect_and_push(
                    &source.path,
                    ComponentOrigin::Single {
                        source_id: source.id.clone(),
                    },
                    None,
                    &mut components,
                    &mut warnings,
                    &mut visited,
                ),
                SourceKind::Library => match child_directories(&source.path) {
                    Ok(children) => {
                        for child in children {
                            scanner.inspect_and_push(
                                &child,
                                ComponentOrigin::Library {
                                    source_id: source.id.clone(),
                                },
                                None,
                                &mut components,
                                &mut warnings,
                                &mut visited,
                            );
                        }
                    }
                    Err(error) => warnings.push(warning_from_error(error)),
                },
                SourceKind::McsAuto => {
                    if work_roots.is_none() && std::env::var_os("MCDH_DISABLE_MCS_SCAN").is_none() {
                        scanner.scan_mcs_category(
                            &source.path,
                            &mut components,
                            &mut warnings,
                            &mut visited,
                        );
                    }
                }
            }
        }

        components.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| path_key(&left.path).cmp(&path_key(&right.path)))
        });
        sources.sort_by_key(|source| path_key(&source.path));

        Ok(DiscoveryResult {
            components,
            sources,
            warnings,
        })
    }

    pub fn get(&self, id: &str) -> Result<ComponentSummary> {
        self.refresh_metadata()?
            .components
            .into_iter()
            .find(|component| component.id == id)
            .map(with_size)
            .ok_or_else(|| CoreError::InvalidInput(format!("找不到组件 ID：{id}")))
    }

    pub(crate) fn get_indexed(&self, id: &str) -> Result<ComponentSummary> {
        self.get_indexed_metadata(id).map(with_size)
    }

    /// Validate the indexed component and read its manifests without walking its contents.
    pub fn get_indexed_metadata(&self, id: &str) -> Result<ComponentSummary> {
        let scanner = self.scanner()?;
        let path = scanner
            .index
            .component_path(id)?
            .ok_or_else(|| CoreError::InvalidInput(format!("找不到组件 ID：{id}")))?;
        let path = canonicalize(&path)?;
        self.inspect_indexed_path(&scanner, &path, false)
    }

    pub(crate) fn register_component(
        &self,
        path: &Path,
        defer_sizes: bool,
    ) -> Result<ComponentSummary> {
        let component = self.inspect_indexed_path(&self.scanner()?, &canonicalize(path)?, true)?;
        Ok(if defer_sizes {
            component
        } else {
            with_size(component)
        })
    }

    fn scanner(&self) -> Result<Scanner> {
        Ok(Scanner {
            index: self.index.component_index()?,
        })
    }

    fn inspect_indexed_path(
        &self,
        scanner: &Scanner,
        path: &Path,
        register: bool,
    ) -> Result<ComponentSummary> {
        let target_key = path_key(path);

        for source in scanner.index.list_sources()? {
            let source_key = path_key(&source.path);
            let direct_child = path
                .parent()
                .is_some_and(|parent| path_key(parent) == source_key);
            let (matches, origin, context) = match source.kind {
                SourceKind::Single => (
                    target_key == source_key,
                    ComponentOrigin::Single {
                        source_id: source.id,
                    },
                    None,
                ),
                SourceKind::Library => (
                    direct_child,
                    ComponentOrigin::Library {
                        source_id: source.id,
                    },
                    None,
                ),
                SourceKind::McsAuto => (
                    direct_child,
                    ComponentOrigin::Mcs {
                        source_path: source.path.clone(),
                    },
                    mcs_context_for_category(&source.path),
                ),
            };
            if matches {
                return scanner.inspect(path, origin, context, None);
            }
        }

        if let Some(category_path) = path.parent()
            && let Some(context) = mcs_context_for_category(category_path)
        {
            if register {
                self.index.add_source(SourceKind::McsAuto, category_path)?;
            }
            return scanner.inspect(
                path,
                ComponentOrigin::Mcs {
                    source_path: category_path.to_path_buf(),
                },
                Some(context),
                None,
            );
        }

        if register {
            let source = self.index.add_source(SourceKind::Single, path)?;
            return scanner.inspect(
                path,
                ComponentOrigin::Single {
                    source_id: source.id,
                },
                None,
                None,
            );
        }

        Err(CoreError::InvalidInput(format!(
            "组件已不在已配置的来源目录中：{}",
            path.display()
        )))
    }

    pub(crate) fn manifest_uuids(&self) -> Result<HashSet<String>> {
        let scanner = self.scanner()?;
        let mut ids = HashSet::new();
        for source in scanner.index.list_sources()? {
            let roots = match source.kind {
                SourceKind::Single => vec![source.path],
                SourceKind::Library | SourceKind::McsAuto => {
                    child_directories(&source.path).unwrap_or_default()
                }
            };
            for root in roots {
                if let Ok(root) = canonicalize(&root)
                    && let Ok(export_source) = scanner.index.component_export_source(&root)
                    && let Ok(paths) = component_manifest_paths(&root, export_source.as_deref())
                {
                    for path in paths {
                        if let Ok(manifest) = read_manifest(&path)
                            && let Some(uuid) = manifest.header_uuid
                        {
                            ids.insert(uuid.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        Ok(ids)
    }
}

struct Scanner {
    index: ComponentIndex,
}

impl Scanner {
    fn scan_mcs(
        &self,
        work_roots: &[PathBuf],
        components: &mut Vec<ComponentSummary>,
        sources: &mut Vec<SourceRecord>,
        warnings: &mut Vec<DiscoveryWarning>,
        visited: &mut HashSet<String>,
    ) {
        for work_root in work_roots {
            let accounts = match child_directories(work_root) {
                Ok(accounts) => accounts,
                Err(CoreError::NotFound(_)) => continue,
                Err(error) => {
                    warnings.push(warning_from_error(error));
                    continue;
                }
            };
            for account_path in accounts {
                let account = account_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                let cpp_root = account_path.join("Cpp");
                for (category, kind, component_type) in MCS_CATEGORIES {
                    let category_path = cpp_root.join(category);
                    if !category_path.is_dir() {
                        continue;
                    }
                    let source_id = mcs_source_id(&category_path);
                    sources.push(SourceRecord {
                        id: source_id,
                        kind: SourceKind::McsAuto,
                        path: category_path.clone(),
                    });
                    let children = match child_directories(&category_path) {
                        Ok(children) => children,
                        Err(error) => {
                            warnings.push(warning_from_error(error));
                            continue;
                        }
                    };
                    for child in children {
                        let context = McsContext {
                            account: account.clone(),
                            category: category.to_owned(),
                            default_kind: kind,
                            default_type: component_type,
                        };
                        self.inspect_and_push(
                            &child,
                            ComponentOrigin::Mcs {
                                source_path: category_path.clone(),
                            },
                            Some(context),
                            components,
                            warnings,
                            visited,
                        );
                    }
                }
            }
        }
    }

    fn scan_mcs_category(
        &self,
        category_path: &Path,
        components: &mut Vec<ComponentSummary>,
        warnings: &mut Vec<DiscoveryWarning>,
        visited: &mut HashSet<String>,
    ) {
        let Some(context) = mcs_context_for_category(category_path) else {
            warnings.push(DiscoveryWarning {
                path: category_path.to_path_buf(),
                message: "MCS 来源必须指向 AddOn、Map、Material 或 Light 分类目录".into(),
            });
            return;
        };
        let children = match child_directories(category_path) {
            Ok(children) => children,
            Err(error) => {
                warnings.push(warning_from_error(error));
                return;
            }
        };
        for child in children {
            self.inspect_and_push(
                &child,
                ComponentOrigin::Mcs {
                    source_path: category_path.to_path_buf(),
                },
                Some(context.clone()),
                components,
                warnings,
                visited,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inspect_and_push(
        &self,
        path: &Path,
        origin: ComponentOrigin,
        mcs_context: Option<McsContext>,
        components: &mut Vec<ComponentSummary>,
        warnings: &mut Vec<DiscoveryWarning>,
        visited: &mut HashSet<String>,
    ) {
        let canonical = match canonicalize(path) {
            Ok(path) => path,
            Err(error) => {
                warnings.push(DiscoveryWarning {
                    path: path.to_path_buf(),
                    message: error.to_string(),
                });
                return;
            }
        };
        if !visited.insert(path_key(&canonical)) {
            return;
        }
        let is_single = matches!(origin_kind(&origin), SourceKind::Single);
        match self.inspect(&canonical, origin, mcs_context, Some(warnings)) {
            Ok(component) => components.push(component),
            Err(CoreError::InvalidComponent(_)) => {
                if is_single {
                    warnings.push(DiscoveryWarning {
                        path: canonical,
                        message: "所选目录不是受支持的组件".into(),
                    });
                }
            }
            Err(error) => warnings.push(warning_from_error(error)),
        }
    }

    fn inspect(
        &self,
        path: &Path,
        origin: ComponentOrigin,
        mcs_context: Option<McsContext>,
        warnings: Option<&mut Vec<DiscoveryWarning>>,
    ) -> Result<ComponentSummary> {
        let component_metadata = match read_component_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                if let Some(warnings) = warnings {
                    warnings.push(DiscoveryWarning {
                        path: metadata_path(path),
                        message: error.to_string(),
                    });
                }
                None
            }
        };
        let work_config = read_optional_json(&path.join("work.mcscfg"))?;
        let export_source = self.index.component_export_source(path)?;
        let manifest_paths = component_manifest_paths(path, export_source.as_deref())?;
        let mut manifests = manifest_paths
            .iter()
            .map(|manifest_path| read_manifest(manifest_path))
            .collect::<Result<Vec<_>>>()?;
        manifests.sort_by_key(|manifest| path_key(&manifest.path));

        let configured_type = work_config
            .as_ref()
            .and_then(|config| config.get("Type"))
            .and_then(Value::as_i64);
        let kind = if let Some(component_type) = configured_type {
            kind_from_mcs_type(component_type)
                .ok_or_else(|| CoreError::InvalidComponent(path.to_path_buf()))?
        } else if let Some(context) = &mcs_context {
            context.default_kind
        } else {
            infer_kind(path, &manifests)
                .ok_or_else(|| CoreError::InvalidComponent(path.to_path_buf()))?
        };

        let mcs = mcs_context.as_ref().map(|context| McsInfo {
            uid: work_config
                .as_ref()
                .and_then(|config| config.get("UID"))
                .and_then(Value::as_str)
                .filter(|uid| !uid.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| file_name(path)),
            component_type: configured_type.unwrap_or(context.default_type),
            account: context.account.clone(),
            category: context.category.clone(),
        });

        let fallback_name = work_config
            .as_ref()
            .and_then(|config| config.get("Name"))
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                export_source
                    .filter(|source| source != path)
                    .map(|_| file_name(path))
            })
            .or_else(|| manifests.iter().find_map(|manifest| manifest.name.clone()))
            .unwrap_or_else(|| file_name(path));
        let name = component_metadata
            .as_ref()
            .map(|metadata| metadata.display_name.clone())
            .unwrap_or(fallback_name);
        let version = manifests.iter().find_map(|manifest| manifest.version);
        let icon_path = find_icon(path, &manifests);
        let metadata = fs::metadata(path).map_err(|error| CoreError::io(path, error))?;
        let modified_at = metadata.modified().ok().map(DateTime::<Utc>::from);
        let created_at = metadata.created().ok().map(DateTime::<Utc>::from);
        let updated_at = work_config
            .as_ref()
            .and_then(|config| config.get("UpdateTime"))
            .and_then(Value::as_str)
            .and_then(parse_mcs_time)
            .or(modified_at);
        let id = self.index.component_id(path)?;
        let tags = match &component_metadata {
            Some(metadata) => metadata.tags.clone(),
            None => self.index.tags(path)?,
        };
        let favorite = component_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.favorite);

        Ok(ComponentSummary {
            id,
            name,
            kind,
            path: path.to_path_buf(),
            origin,
            mcs,
            manifests,
            version,
            tags,
            favorite,
            icon_path,
            updated_at,
            modified_at,
            created_at,
            size_bytes: None,
        })
    }
}

#[derive(Debug, Clone)]
struct McsContext {
    account: Option<String>,
    category: String,
    default_kind: ComponentKind,
    default_type: i64,
}

fn mcs_context_for_category(path: &Path) -> Option<McsContext> {
    let category = path.file_name()?.to_string_lossy();
    let (default_kind, default_type) = MCS_CATEGORIES
        .iter()
        .find(|(name, _, _)| name.eq_ignore_ascii_case(&category))
        .map(|(_, kind, component_type)| (*kind, *component_type))?;
    let account = path
        .parent()
        .filter(|parent| {
            parent
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Cpp"))
        })
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    Some(McsContext {
        account,
        category: category.into_owned(),
        default_kind,
        default_type,
    })
}

fn discover_mcs_category_paths(work_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut categories = Vec::new();
    for work_root in work_roots {
        let Ok(accounts) = child_directories(work_root) else {
            continue;
        };
        for account in accounts {
            push_mcs_categories(&account.join("Cpp"), &mut categories);
        }
    }
    categories.sort_by_key(|path| path_key(path));
    categories.dedup_by(|left, right| path_key(left) == path_key(right));
    categories
}

fn expand_mcs_source_path(path: &Path) -> Result<Vec<PathBuf>> {
    let path = canonicalize(path)?;
    let mut categories = Vec::new();
    if mcs_context_for_category(&path).is_some() {
        categories.push(path.clone());
    }
    if path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Cpp"))
    {
        push_mcs_categories(&path, &mut categories);
    }
    push_mcs_categories(&path.join("Cpp"), &mut categories);
    categories.extend(discover_mcs_category_paths(std::slice::from_ref(&path)));
    for work in [
        path.join("work"),
        path.join("MCStudioDownload").join("work"),
    ] {
        categories.extend(discover_mcs_category_paths(&[work]));
    }
    categories.sort_by_key(|category| path_key(category));
    categories.dedup_by(|left, right| path_key(left) == path_key(right));
    if categories.is_empty() {
        return Err(CoreError::InvalidInput(
            "所选目录下没有找到 MCS 的 AddOn、Map、Material 或 Light 分类".into(),
        ));
    }
    Ok(categories)
}

fn push_mcs_categories(cpp_root: &Path, categories: &mut Vec<PathBuf>) {
    for (category, _, _) in MCS_CATEGORIES {
        let path = cpp_root.join(category);
        if path.is_dir() {
            categories.push(path);
        }
    }
}

fn child_directories(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.exists() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    let mut children = fs::read_dir(path)
        .map_err(|error| CoreError::io(path, error))?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            entry
                .file_type()
                .ok()
                .filter(|file_type| file_type.is_dir() && !file_type.is_symlink())
                .map(|_| entry.path())
        })
        .collect::<Vec<_>>();
    children.sort_by_cached_key(|child| path_key(child));
    Ok(children)
}

fn parse_mcs_time(value: &str) -> Option<DateTime<Utc>> {
    if let Ok(value) = DateTime::parse_from_rfc3339(value) {
        return Some(value.with_timezone(&Utc));
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(value) = NaiveDateTime::parse_from_str(value, format)
            && let Some(value) = Local.from_local_datetime(&value).single()
        {
            return Some(value.with_timezone(&Utc));
        }
    }
    None
}

fn with_sizes(mut result: DiscoveryResult) -> DiscoveryResult {
    for component in &mut result.components {
        component.size_bytes = Some(directory_size(&component.path));
    }
    result
}

fn with_size(mut component: ComponentSummary) -> ComponentSummary {
    component.size_bytes = Some(directory_size(&component.path));
    component
}

fn directory_size(root: &Path) -> u64 {
    WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_file() && !entry.file_type().is_symlink())
        .filter_map(|entry| entry.metadata().ok().map(|metadata| metadata.len()))
        .sum()
}

fn read_optional_json(path: &Path) -> Result<Option<Value>> {
    if !path.is_file() {
        return Ok(None);
    }
    read_json(path).map(Some)
}

fn read_json(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path).map_err(|error| CoreError::io(path, error))?;
    parse_jsonc(&text, path)
}

fn find_manifest_paths(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    push_file(&mut paths, root.join("manifest.json"));
    for child in child_directories(root)? {
        push_file(&mut paths, child.join("manifest.json"));
    }
    for pack_root in [root.join("behavior_packs"), root.join("resource_packs")] {
        if !pack_root.is_dir() {
            continue;
        }
        for child in child_directories(&pack_root)? {
            push_file(&mut paths, child.join("manifest.json"));
        }
    }
    paths.sort_by_key(|path| path_key(path));
    paths.dedup_by(|left, right| path_key(left) == path_key(right));
    Ok(paths)
}

fn component_manifest_paths(root: &Path, export_source: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(source) = export_source
        && let Ok(source) = canonicalize(source)
        && source.starts_with(root)
    {
        return find_manifest_paths(&source);
    }
    find_manifest_paths(root)
}

fn push_file(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if path.is_file() {
        paths.push(path);
    }
}

fn read_manifest(path: &Path) -> Result<ManifestSummary> {
    let document = read_json(path)?;
    let header = document.get("header");
    let version = header
        .and_then(|header| header.get("version"))
        .and_then(version_array);
    let mut module_types = document
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|module| module.get("type").and_then(Value::as_str))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    module_types.sort();
    module_types.dedup();
    Ok(ManifestSummary {
        path: path.to_path_buf(),
        name: header
            .and_then(|header| header.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(ToOwned::to_owned),
        header_uuid: header
            .and_then(|header| header.get("uuid"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        version,
        module_types,
    })
}

fn version_array(value: &Value) -> Option<[u64; 3]> {
    let values = value.as_array()?;
    if values.len() != 3 {
        return None;
    }
    Some([
        values[0].as_u64()?,
        values[1].as_u64()?,
        values[2].as_u64()?,
    ])
}

fn kind_from_mcs_type(component_type: i64) -> Option<ComponentKind> {
    match component_type {
        1 => Some(ComponentKind::Map),
        3 | 4 => Some(ComponentKind::Material),
        7 => Some(ComponentKind::Addon),
        _ => None,
    }
}

fn infer_kind(root: &Path, manifests: &[ManifestSummary]) -> Option<ComponentKind> {
    if root.join("db").is_dir()
        || root.join("level.dat").is_file()
        || root.join("behavior_packs").is_dir()
        || root.join("resource_packs").is_dir()
    {
        return Some(ComponentKind::Map);
    }
    let root_manifest = manifests
        .iter()
        .find(|manifest| manifest.path.parent() == Some(root));
    if let Some(manifest) = root_manifest {
        if manifest
            .module_types
            .iter()
            .any(|module_type| module_type == "data" || module_type == "script")
        {
            return Some(ComponentKind::Addon);
        }
        if manifest
            .module_types
            .iter()
            .any(|module_type| module_type == "resources")
        {
            return Some(ComponentKind::Material);
        }
    }
    (!manifests.is_empty()).then_some(ComponentKind::Addon)
}

fn find_icon(root: &Path, manifests: &[ManifestSummary]) -> Option<PathBuf> {
    for name in [
        "pack_icon.png",
        "world_icon.jpeg",
        "world_icon.jpg",
        "world_icon.png",
    ] {
        let path = root.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    manifests.iter().find_map(|manifest| {
        let path = manifest.path.parent()?.join("pack_icon.png");
        path.is_file().then_some(path)
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn origin_kind(origin: &ComponentOrigin) -> SourceKind {
    match origin {
        ComponentOrigin::Mcs { .. } => SourceKind::McsAuto,
        ComponentOrigin::Single { .. } => SourceKind::Single,
        ComponentOrigin::Library { .. } => SourceKind::Library,
    }
}

fn mcs_source_id(path: &Path) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_URL, path_key(path).as_bytes()).to_string()
}

fn warning_from_error(error: CoreError) -> DiscoveryWarning {
    DiscoveryWarning {
        path: error.path().unwrap_or_else(|| Path::new("")).to_path_buf(),
        message: error.to_string(),
    }
}

#[cfg(windows)]
fn automatic_mcs_work_roots() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

    if std::env::var_os("MCDH_DISABLE_MCS_SCAN").is_some() {
        return Vec::new();
    }
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|index| mask & (1 << index) != 0)
        .map(|index| {
            let drive = char::from(b'A' + index as u8);
            PathBuf::from(format!("{drive}:\\MCStudioDownload\\work"))
        })
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(not(windows))]
fn automatic_mcs_work_roots() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_json(path: &Path, value: Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }

    fn manifest(name: &str, module_type: &str) -> Value {
        serde_json::json!({
            "format_version": 2,
            "header": {
                "name": name,
                "uuid": Uuid::new_v4(),
                "version": [1, 2, 3]
            },
            "modules": [{
                "type": module_type,
                "uuid": Uuid::new_v4(),
                "version": [1, 2, 3]
            }]
        })
    }

    #[test]
    fn discovers_mcs_and_generic_components_without_duplicates() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("state/mcdh.db");
        let index = LocalIndex::open(db).unwrap();
        let work = temp.path().join("MCStudioDownload/work");

        let addon = work.join("dev@example/Cpp/AddOn/addon-id");
        write_json(
            &addon.join("work.mcscfg"),
            serde_json::json!({"UID": "addon-id", "Type": 7, "Name": "测试模组"}),
        );
        write_json(
            &addon.join("behavior_pack_demo/manifest.json"),
            manifest("behavior", "data"),
        );
        write_json(
            &addon.join("resource_pack_demo/manifest.json"),
            manifest("resource", "resources"),
        );

        let material = temp.path().join("library/材质包");
        write_json(
            &material.join("manifest.json"),
            manifest("漂亮材质", "resources"),
        );
        index
            .add_source(SourceKind::Library, temp.path().join("library"))
            .unwrap();
        index.add_source(SourceKind::Single, &material).unwrap();

        let result = DiscoveryService::new(index)
            .refresh_with_mcs_work_roots(&[work])
            .unwrap();
        assert_eq!(result.components.len(), 2);
        assert_eq!(result.sources.len(), 3);
        let addon = result
            .components
            .iter()
            .find(|component| component.kind == ComponentKind::Addon)
            .unwrap();
        assert_eq!(addon.name, "测试模组");
        assert_eq!(
            addon.mcs.as_ref().unwrap().account.as_deref(),
            Some("dev@example")
        );
        let material = result
            .components
            .iter()
            .find(|component| component.kind == ComponentKind::Material)
            .unwrap();
        assert_eq!(material.name, "漂亮材质");
        assert_eq!(material.version, Some([1, 2, 3]));
    }

    #[test]
    fn applies_portable_metadata_and_keeps_components_with_invalid_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("state/mcdh.db")).unwrap();
        let library = temp.path().join("library");
        let configured = library.join("configured");
        let broken = library.join("broken");
        let legacy = library.join("legacy");
        for (path, name) in [
            (&configured, "Manifest 配置"),
            (&broken, "损坏配置回退"),
            (&legacy, "旧组件"),
        ] {
            write_json(&path.join("manifest.json"), manifest(name, "resources"));
        }
        write_json(
            &configured.join(".mcdh.json"),
            serde_json::json!({
                "schema_version": 1,
                "display_name": "自定义显示名称",
                "tags": ["收藏", "开发"],
                "favorite": true
            }),
        );
        fs::write(broken.join(".mcdh.json"), b"{broken json").unwrap();
        index.set_tags(&broken, &["旧标签".into()]).unwrap();
        index.set_tags(&legacy, &["数据库标签".into()]).unwrap();
        index.add_source(SourceKind::Library, &library).unwrap();

        let result = DiscoveryService::new(index)
            .refresh_with_mcs_work_roots(&[])
            .unwrap();
        assert_eq!(result.components.len(), 3);
        let configured = result
            .components
            .iter()
            .find(|component| component.path == configured)
            .unwrap();
        assert_eq!(configured.name, "自定义显示名称");
        assert_eq!(configured.tags, vec!["开发", "收藏"]);
        assert!(configured.favorite);

        let broken = result
            .components
            .iter()
            .find(|component| component.path == broken)
            .unwrap();
        assert_eq!(broken.name, "损坏配置回退");
        assert_eq!(broken.tags, vec!["旧标签"]);
        assert!(!broken.favorite);
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].path.ends_with(".mcdh.json"));

        assert!(!legacy.join(".mcdh.json").exists());
    }

    #[test]
    fn recognizes_blank_mcs_maps_and_ignores_skin() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("mcdh.db")).unwrap();
        let work = temp.path().join("work");
        let map = work.join("account/Cpp/Map/map-id");
        write_json(
            &map.join("work.mcscfg"),
            serde_json::json!({"UID": "map-id", "Type": 1, "Name": "空白地图"}),
        );
        let skin = work.join("account/Cpp/Skin/skin-id");
        write_json(
            &skin.join("work.mcscfg"),
            serde_json::json!({"UID": "skin-id", "Type": 5, "Name": "皮肤"}),
        );

        let result = DiscoveryService::new(index)
            .refresh_with_mcs_work_roots(&[work])
            .unwrap();
        assert_eq!(result.components.len(), 1);
        assert_eq!(result.components[0].kind, ComponentKind::Map);
        assert_eq!(result.components[0].name, "空白地图");
    }

    #[test]
    fn recognizes_all_supported_mcs_and_generic_kinds_and_reports_bad_json() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("mcdh.db")).unwrap();
        let work = temp.path().join("work");
        for (category, uid, component_type) in [
            ("Map", "map-id", 1),
            ("Material", "material-id", 3),
            ("Light", "light-id", 4),
            ("AddOn", "addon-id", 7),
        ] {
            write_json(
                &work.join(format!("account/Cpp/{category}/{uid}/work.mcscfg")),
                serde_json::json!({"UID": uid, "Type": component_type, "Name": category}),
            );
        }

        let library = temp.path().join("中文组件库");
        write_json(
            &library.join("普通模组/behavior/manifest.json"),
            manifest("普通模组", "data"),
        );
        write_json(
            &library.join("普通材质/manifest.json"),
            manifest("普通材质", "resources"),
        );
        fs::create_dir_all(library.join("普通地图/db")).unwrap();
        fs::create_dir_all(library.join("损坏组件")).unwrap();
        fs::write(library.join("损坏组件/manifest.json"), b"{broken json").unwrap();
        index.add_source(SourceKind::Library, &library).unwrap();

        let result = DiscoveryService::new(index)
            .refresh_with_mcs_work_roots(&[work])
            .unwrap();
        assert_eq!(result.components.len(), 7);
        assert_eq!(
            result
                .components
                .iter()
                .filter(|component| component.kind == ComponentKind::Addon)
                .count(),
            2
        );
        assert_eq!(
            result
                .components
                .iter()
                .filter(|component| component.kind == ComponentKind::Material)
                .count(),
            3
        );
        assert_eq!(
            result
                .components
                .iter()
                .filter(|component| component.kind == ComponentKind::Map)
                .count(),
            2
        );
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].message.contains("JSON"));
    }

    #[test]
    fn metadata_refresh_matches_full_discovery_and_reads_external_changes() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("state/db")).unwrap();
        index.set_setting("mcs_initial_scan_done", "true").unwrap();
        let library = temp.path().join("library");
        let root = library.join("project");
        let pack = root.join("src/BP/manifest.json");
        write_json(&pack, manifest("Pack", "data"));
        write_json(
            &library.join("other/manifest.json"),
            manifest("Other", "resources"),
        );
        fs::write(root.join(".mcdh.json"), "{broken").unwrap();
        let id = index.set_tags(&root, &["legacy".into()]).unwrap();
        index
            .store_component_export_source(&id, Path::new("src"))
            .unwrap();
        index.add_source(SourceKind::Library, &library).unwrap();
        let service = DiscoveryService::new(index);

        let fast = service.refresh_metadata().unwrap();
        let mut full = service.refresh().unwrap();
        assert_eq!(fast.components.len(), 2);
        assert_eq!(fast.warnings.len(), 1);
        for component in &mut full.components {
            assert!(component.size_bytes.take().unwrap() > 0);
        }
        assert_eq!(fast, full);
        let project = fast.components.iter().find(|c| c.id == id).unwrap();
        assert_eq!(project.name, "project");
        assert_eq!(project.tags, ["legacy"]);
        assert_eq!(project.manifests[0].name.as_deref(), Some("Pack"));

        write_json(&pack, manifest("Changed", "data"));
        let updated = service.refresh_metadata().unwrap();
        let project = updated.components.iter().find(|c| c.id == id).unwrap();
        assert_eq!(project.manifests[0].name.as_deref(), Some("Changed"));
    }

    #[test]
    fn persists_custom_mcs_paths_and_reports_sort_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let index = LocalIndex::open(temp.path().join("state/mcdh.db")).unwrap();
        let work = temp.path().join("custom-work");
        let addon = work.join("account/Cpp/AddOn/addon-id");
        write_json(
            &addon.join("work.mcscfg"),
            serde_json::json!({
                "UID": "addon-id",
                "Type": 7,
                "Name": "持久化来源",
                "UpdateTime": "2026-08-09 10:30:00"
            }),
        );
        write_json(
            &addon.join("behavior/manifest.json"),
            manifest("持久化来源", "data"),
        );

        let discovery = DiscoveryService::new(index.clone());
        let sources = discovery.add_mcs_source_path(&work).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].kind, SourceKind::McsAuto);

        let result = discovery.refresh().unwrap();
        assert_eq!(result.components.len(), 1);
        let component = &result.components[0];
        assert_eq!(component.name, "持久化来源");
        assert!(component.updated_at.is_some());
        assert!(component.modified_at.is_some());
        assert!(component.created_at.is_some());
        assert!(component.size_bytes.unwrap() > 0);
    }
}

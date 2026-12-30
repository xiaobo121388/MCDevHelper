use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    Addon,
    Material,
    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    McsAuto,
    Single,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityPolicy {
    Preserve,
    Regenerate,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionPart {
    Major,
    Minor,
    Patch,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentMode {
    #[default]
    Clean,
    Full,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportConflictPolicy {
    #[default]
    Rename,
    Overwrite,
    Error,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub developer_nickname: String,
    pub developer_account: String,
    pub developer_user_id: String,
    pub default_destination: Option<PathBuf>,
    pub theme: ThemePreference,
    pub color_preset: ColorPreset,
    pub quick_export: QuickExportSettings,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPreset {
    #[default]
    Fluent,
    Cupertino,
    Graphite,
    Violet,
    Rose,
    Amber,
    Cyan,
    Coral,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            developer_nickname: "MCDH".into(),
            developer_account: "mcdh@local.invalid".into(),
            developer_user_id: "0".into(),
            default_destination: None,
            theme: ThemePreference::System,
            color_preset: ColorPreset::Fluent,
            quick_export: QuickExportSettings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickExportSettings {
    pub destination: Option<PathBuf>,
    pub custom_profile_id: Option<String>,
    pub regenerate_uuids: bool,
    pub bump_version: bool,
    pub version_part: VersionPart,
    pub content_mode: ContentMode,
    pub conflict_policy: ExportConflictPolicy,
}

impl Default for QuickExportSettings {
    fn default() -> Self {
        Self {
            destination: None,
            custom_profile_id: None,
            regenerate_uuids: true,
            bump_version: true,
            version_part: VersionPart::Patch,
            content_mode: ContentMode::Clean,
            conflict_policy: ExportConflictPolicy::Rename,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickExportRequest {
    pub component_id: String,
    pub destination: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickExportPhase {
    Preparing,
    Uuid,
    Version,
    Exporting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McsTemplateIdentity {
    pub developer_nickname: String,
    pub developer_account: String,
    pub developer_user_id: String,
    pub namespace: String,
}

impl Default for McsTemplateIdentity {
    fn default() -> Self {
        let settings = AppSettings::default();
        Self {
            developer_nickname: settings.developer_nickname,
            developer_account: settings.developer_account,
            developer_user_id: settings.developer_user_id,
            namespace: "mcdh".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRecord {
    pub id: String,
    pub kind: SourceKind,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ComponentOrigin {
    Mcs { source_path: PathBuf },
    Single { source_id: String },
    Library { source_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McsInfo {
    pub uid: String,
    pub component_type: i64,
    pub account: Option<String>,
    pub category: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub path: PathBuf,
    pub name: Option<String>,
    pub header_uuid: Option<String>,
    pub version: Option<[u64; 3]>,
    pub module_types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSummary {
    pub id: String,
    pub name: String,
    pub kind: ComponentKind,
    pub path: PathBuf,
    pub origin: ComponentOrigin,
    pub mcs: Option<McsInfo>,
    pub manifests: Vec<ManifestSummary>,
    pub version: Option<[u64; 3]>,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub icon_path: Option<PathBuf>,
    pub updated_at: Option<DateTime<Utc>>,
    pub modified_at: Option<DateTime<Utc>>,
    pub created_at: Option<DateTime<Utc>>,
    /// None for metadata-only lookups that skip recursive directory traversal.
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentMetadata {
    pub schema_version: u64,
    pub display_name: String,
    pub tags: Vec<String>,
    pub favorite: bool,
}

impl ComponentMetadata {
    pub fn new(display_name: impl Into<String>, tags: Vec<String>, favorite: bool) -> Self {
        Self {
            schema_version: 1,
            display_name: display_name.into(),
            tags,
            favorite,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationResult {
    pub component: Option<ComponentSummary>,
    pub actual_path: PathBuf,
    pub modified_files: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateComponentRequest {
    pub name: String,
    pub kind: ComponentKind,
    pub destination: PathBuf,
    pub mcs_compatible: bool,
    #[serde(default)]
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyComponentRequest {
    pub component_id: String,
    pub destination: PathBuf,
    pub mcs_compatible: bool,
    pub identity_policy: IdentityPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveComponentRequest {
    pub component_id: String,
    pub destination: PathBuf,
    pub mcs_compatible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportComponentRequest {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub mcs_compatible: bool,
    pub identity_policy: IdentityPolicy,
    #[serde(default)]
    pub content_mode: ContentMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportComponentRequest {
    pub component_id: String,
    pub destination: PathBuf,
    #[serde(default)]
    pub content_mode: ContentMode,
    #[serde(default)]
    pub conflict_policy: ExportConflictPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSourceInfo {
    pub path: PathBuf,
    pub configured: bool,
    pub valid: bool,
    pub issue: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetComponentMetadataRequest {
    pub component_id: String,
    pub display_name: String,
    pub tags: Vec<String>,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetComponentTagsRequest {
    pub component_id: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BumpManifestVersionRequest {
    pub component_id: String,
    pub part: VersionPart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VsCodeStatus {
    pub available: bool,
    pub path: Option<PathBuf>,
    pub custom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryWarning {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryResult {
    pub components: Vec<ComponentSummary>,
    pub sources: Vec<SourceRecord>,
    pub warnings: Vec<DiscoveryWarning>,
}

//! 输入偏好的序列化与后台存储。按键路径只使用已加载配置。
mod input;
mod product;
mod resources;
mod runtime;
mod storage;

pub const CANDIDATE_DEFINITIONS_FILE: &str = "candidate-definitions.json";

pub use input::{
    InputFuzzyPair, InputPreferences, InputPreferencesRepository, InputScheme, InputSettingsError,
    InputSettingsStatus, LoadedInputPreferences, PunctuationPreference, TranslationShortcuts,
};
pub use product::{prepare_user_layer, product_search_config, startup_snapshot};
pub use resources::{
    DictionaryArtifact, DictionaryIdentity, LanguageResourceConfig, LanguageResourceIdentity,
    LanguageResourceManager, LanguageResourceRepository, PreparedLanguageResources, ResourceAction,
    ResourceAdmission, ResourceError, ResourceReceipt, ResourceSlot, ResourceState,
};
pub use runtime::{
    RuntimeSettingsReason, RuntimeSettingsReceipt, RuntimeSettingsStatus, RuntimeSettingsWatch,
    read_runtime_receipts,
};
pub use storage::{read_bounded, write_atomic};

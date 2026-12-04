//! 平台无关输入状态机；宿主负责执行提交请求并同步确认结果。

mod mixed;
mod recent_context;
pub use recent_context::ResearchLocalInput;
mod sentence;
pub use sentence::{
    CandidateProvenance, CandidateTimings, DeepCandidateRequest, DeepCandidateResult, EdgeSource,
    ExperimentalDiagnostic, ExperimentalStrategy, LanguageSnapshot, MAX_DEEP_SNAPSHOT_BYTES,
    RealtimeDiagnostic, ResearchLanguageSnapshot, SearchCapacityBounds, SearchDiagnostic,
    SearchPath, SearchSnapshot, WordResearchPolicy, entry_fingerprint,
};

use cloudleaf_dictionary::Dictionary;
pub use cloudleaf_pinyin::{
    CorrectionConfig, DoublePinyinLayout, FuzzyDirection, FuzzyPair, FuzzyRule, PinyinScheme,
    SchemeConfig,
};
pub use cloudleaf_search::augmentation::LightweightRerank;
use cloudleaf_types::{
    Candidate, CommitRequest, CoreError, ErrorCode, EventResult, InputEvent, InputFrame, InputMode,
    InputState, Key, KeyDisposition,
};
use std::sync::Arc;

/// 首期每页最多显示五个候选，数字快捷键按当前页编号。
pub const DEFAULT_PAGE_SIZE: usize = 5;
/// 单次生成的候选总数上限。
pub const MAX_CANDIDATES: usize = 50;
/// 显式确认的整段译文，与拼音预编辑分别限制大小。
pub const MAX_TRANSLATION_COMMIT_BYTES: usize = 16 * 1024;
const MAX_LITERAL_COMMIT_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputConfig {
    pub page_size: usize,
    pub max_candidates: usize,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            page_size: DEFAULT_PAGE_SIZE,
            max_candidates: MAX_CANDIDATES,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PunctuationMode {
    #[default]
    Chinese,
    Ascii,
}

impl PunctuationMode {
    fn output(self, character: char) -> Option<char> {
        let mapped = chinese_punctuation(character)?;
        Some(match self {
            Self::Chinese => mapped,
            Self::Ascii => character,
        })
    }
}

/// 拥有当前组合上下文的同步输入引擎。
pub struct InputEngine {
    config: InputConfig,
    dictionary: Dictionary,
    sentence: Option<sentence::SentenceBackend>,
    search_diagnostic: Option<SearchDiagnostic>,
    state: InputState,
    mode: InputMode,
    revision: u64,
    preedit: String,
    cursor: usize,
    candidates: Vec<Candidate>,
    highlighted: Option<usize>,
    page_start: usize,
    next_commit_id: u64,
    pending_commit: Option<CommitRequest>,
    failed_commit: Option<CommitRequest>,
    translation_commit_id: Option<u64>,
    pending_selection: Option<SelectionEvidence>,
    punctuation: PunctuationMode,
    mixed_input: bool,
    mixed_has_literal: bool,
    mixed_trailing_literal: bool,
    numeric_selection: bool,
}

/// 持有独占借用，保证双引擎都能先完成预检，再统一发布设置。
pub struct PreparedIdleInput<'a> {
    engine: &'a mut InputEngine,
    preferences: InputConfig,
    scheme: SchemeConfig,
    mixed: bool,
    punctuation: PunctuationMode,
}

impl PreparedIdleInput<'_> {
    pub fn apply(self) {
        let engine = self.engine;
        engine.config = self.preferences;
        engine.mixed_input = self.mixed;
        engine.punctuation = self.punctuation;
        let sentence = engine.sentence.as_mut().expect("已预检搜索后端");
        sentence.apply_preferences(self.preferences.max_candidates, self.scheme);
        // 仅在空组合更新；推进输入修订使旧来源与候选失效。
        engine.advance_revision();
        engine.search_diagnostic = None;
    }
}

pub struct PreparedIdleResources<'a> {
    engine: &'a mut InputEngine,
    replacement: sentence::SentenceBackend,
}

impl PreparedIdleResources<'_> {
    pub fn capacity_bounds(&self) -> SearchCapacityBounds {
        self.replacement.capacity_bounds()
    }

    pub fn apply(self) {
        self.engine.sentence = Some(self.replacement);
        self.engine.advance_revision();
        self.engine.search_diagnostic = None;
    }
}

/// 只证明当前引擎确实选择过候选；本对象不证明宿主Applied，不能自行触发学习。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionEvidence {
    pub commit_id: u64,
    pub revision: u64,
    pub candidate_id: String,
    pub snapshot_version: String,
    pub model_version: Option<String>,
    pub scheme_version: Option<String>,
    pub entries: Vec<(String, String)>,
}

/// 翻译来源所依赖的输入资源。会话、epoch 和修订由宿主单独绑定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationSourceIdentity {
    pub candidate_id: Option<String>,
    pub lexicon: Option<String>,
    pub input_model: Option<String>,
    pub scheme: Option<String>,
}

impl InputEngine {
    /// 新引擎处于未激活状态，使用中文模式；词典由宿主在按键路径外加载。
    pub fn new(dictionary: Dictionary) -> Self {
        Self::with_config(dictionary, InputConfig::default()).expect("默认输入配置必须有效")
    }

    pub fn with_config(dictionary: Dictionary, config: InputConfig) -> Result<Self, CoreError> {
        if !(1..=9).contains(&config.page_size)
            || config.max_candidates == 0
            || config.max_candidates > cloudleaf_candidate::MAX_CANDIDATES
        {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "候选页大小或候选预算无效",
            ));
        }
        Ok(Self {
            config,
            dictionary,
            sentence: None,
            search_diagnostic: None,
            state: InputState::Inactive,
            mode: InputMode::Chinese,
            revision: 0,
            preedit: String::new(),
            cursor: 0,
            candidates: Vec::new(),
            highlighted: None,
            page_start: 0,
            next_commit_id: 1,
            pending_commit: None,
            failed_commit: None,
            translation_commit_id: None,
            pending_selection: None,
            punctuation: PunctuationMode::default(),
            mixed_input: false,
            mixed_has_literal: false,
            mixed_trailing_literal: false,
            numeric_selection: false,
        })
    }

    /// 仅显式实验构造启用整句搜索；词典已在宿主加载阶段核验并建立索引。
    pub fn with_search(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        config: InputConfig,
    ) -> Result<Self, CoreError> {
        if search_config.output_k > config.max_candidates {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "搜索候选数超过输入帧预算",
            ));
        }
        let backend = sentence::SentenceBackend::new(snapshot, search_config)?;
        let mut engine = Self::with_config(Dictionary::empty(), config)?;
        engine.sentence = Some(backend);
        Ok(engine)
    }

    /// 使用已校验的受限词语重排。
    pub fn with_research_context(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        research: Arc<ResearchLanguageSnapshot>,
        config: InputConfig,
    ) -> Result<Self, CoreError> {
        let mut engine = if search_config.ranker == cloudleaf_search::Ranker::CharacterBigram {
            let character = research.character_for_pool().ok_or_else(|| {
                CoreError::new(ErrorCode::InvalidConfig, "字符召回池缺少字符模型")
            })?;
            Self::with_language(snapshot, search_config, character, None, config)?
        } else {
            Self::with_search(snapshot, search_config, config)?
        };
        let backend = engine.sentence.take().expect("搜索引擎必有后端");
        engine.sentence = Some(backend.with_research(research)?);
        Ok(engine)
    }

    pub fn search_diagnostic(&self) -> Option<&SearchDiagnostic> {
        self.search_diagnostic.as_ref()
    }

    pub fn pending_selection(&self) -> Option<&SelectionEvidence> {
        self.pending_selection.as_ref()
    }
    pub fn search_resources(&self) -> Option<(Arc<SearchSnapshot>, Option<Arc<LanguageSnapshot>>)> {
        self.sentence
            .as_ref()
            .map(sentence::SentenceBackend::snapshots)
    }

    pub fn search_snapshot_version(&self) -> Option<&str> {
        self.sentence
            .as_ref()
            .map(sentence::SentenceBackend::snapshot_version)
    }

    pub fn translation_source_identity(
        &self,
        candidate_id: Option<String>,
    ) -> TranslationSourceIdentity {
        TranslationSourceIdentity {
            candidate_id,
            lexicon: self.search_snapshot_version().map(str::to_owned),
            input_model: self
                .sentence
                .as_ref()
                .and_then(|backend| backend.scoring_version())
                .map(str::to_owned),
            scheme: self.pinyin_scheme().map(SchemeConfig::version_id),
        }
    }

    pub fn validate_search_resources(
        &self,
        snapshot: Arc<SearchSnapshot>,
        language: Option<Arc<LanguageSnapshot>>,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "未决事务不能发布用户词库",
            ));
        }
        if self.revision == u64::MAX {
            return Err(CoreError::new(ErrorCode::InvalidInput, "修订号耗尽"));
        }
        self.sentence
            .as_ref()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "非整句后端"))?
            .resources(snapshot, language)?;
        Ok(())
    }
    pub fn replace_search_resources(
        &mut self,
        snapshot: Arc<SearchSnapshot>,
        language: Option<Arc<LanguageSnapshot>>,
    ) -> Result<(), CoreError> {
        self.validate_search_resources(snapshot.clone(), language.clone())?;
        self.sentence = Some(
            self.sentence
                .as_ref()
                .unwrap()
                .resources(snapshot, language)?,
        );
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive
        }
        Ok(())
    }

    /// 切换当前会话的候选实验，使上一修订的候选身份失效。
    pub fn configure_experimental_strategy(
        &mut self,
        strategy: ExperimentalStrategy,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "候选提交事务未清理，不能切换实验策略",
            ));
        }
        if self.revision == u64::MAX {
            return Err(CoreError::new(ErrorCode::InvalidInput, "修订号耗尽"));
        }
        self.sentence
            .as_mut()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "非整句后端"))?
            .set_experimental_strategy(strategy)?;
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    /// 通过离线诊断显式启用。通常按键不读取计时钟。
    pub fn set_candidate_profiling(&mut self, enabled: bool) {
        if let Some(backend) = &mut self.sentence {
            backend.profile_candidates = enabled;
        }
    }

    /// 执行引擎保留深度准备，双引擎宿主应关闭投影端的保留。
    pub fn set_deep_candidate_capture(&mut self, enabled: bool) {
        if let Some(backend) = &mut self.sentence {
            backend.set_deep_capture(enabled);
        }
    }

    /// 请求消耗当前组合的一份预检快照。宿主须同时绑定本次输入修订与目标会话。
    pub fn prepare_deep_candidates(&mut self) -> Result<DeepCandidateRequest, CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(ErrorCode::CommitPending, "提交事务未结束"));
        }
        if self.state != InputState::CandidatesVisible || self.mixed_has_literal {
            return Err(CoreError::new(
                ErrorCode::InvalidInput,
                "当前组合不可请求深度候选",
            ));
        }
        self.sentence
            .as_mut()
            .and_then(|backend| {
                backend.take_deep(
                    &self.preedit,
                    &self.candidates,
                    self.revision,
                    self.config.max_candidates,
                )
            })
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidInput, "当前修订没有可用的深度快照"))
    }

    /// 仅供经过预检的投影端，为同一深度请求登记自己的当前身份。
    pub fn bind_deep_projection(
        &self,
        request: &mut DeepCandidateRequest,
    ) -> Result<(), CoreError> {
        if self.state == InputState::CandidatesVisible
            && self.sentence.as_ref().is_some_and(|backend| {
                backend.bind_projection(request, self.revision, &self.preedit, &self.candidates)
            })
        {
            Ok(())
        } else {
            Err(CoreError::new(
                ErrorCode::StaleCandidate,
                "深度请求与当前投影不匹配",
            ))
        }
    }

    /// 每套引擎使用宿主为它记录的修订，候选路径身份与资源必须完全吻合。
    pub fn validate_deep_candidates(
        &self,
        expected_revision: u64,
        deep: &DeepCandidateResult,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(ErrorCode::CommitPending, "提交事务未结束"));
        }
        if expected_revision != self.revision
            || self.revision == u64::MAX
            || self.state != InputState::CandidatesVisible
            || !deep.is_publishable()
            || deep.candidates.len() > self.config.max_candidates
            || !self.sentence.as_ref().is_some_and(|backend| {
                backend.matches_deep(deep, self.revision, &self.preedit, &self.candidates)
            })
        {
            return Err(CoreError::new(
                ErrorCode::StaleCandidate,
                "深度候选不属于当前可发布的帧",
            ));
        }
        Ok(())
    }

    /// 只能在明确用户动作后由当前事件所有者发布；此操作不触发提交。
    pub fn publish_deep_candidates(
        &mut self,
        expected_revision: u64,
        deep: &DeepCandidateResult,
    ) -> Result<InputFrame, CoreError> {
        self.validate_deep_candidates(expected_revision, deep)?;
        self.advance_revision();
        self.candidates.clone_from(&deep.candidates);
        let diagnostic = self.search_diagnostic.as_mut().expect("已验证的整句诊断");
        diagnostic.paths.clone_from(&deep.paths);
        diagnostic.experiment = Some(Box::new(deep.experiment.clone()));
        diagnostic.guaranteed = false;
        diagnostic.finite_pool_only = true;
        self.highlighted = Some(0);
        self.page_start = 0;
        self.numeric_selection = false;
        Ok(self.frame())
    }

    /// 显式研发模型；构造前由宿主完成文件读取与模型身份核验。
    pub fn with_language(
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        language: Arc<LanguageSnapshot>,
        left_word: Option<String>,
        config: InputConfig,
    ) -> Result<Self, CoreError> {
        if search_config.output_k > config.max_candidates {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "搜索候选数超过输入帧预算",
            ));
        }
        let backend = sentence::SentenceBackend::configured(
            snapshot,
            search_config,
            Some(language),
            left_word,
        )?;
        let mut engine = Self::with_config(Dictionary::empty(), config)?;
        engine.sentence = Some(backend);
        Ok(engine)
    }

    /// 仅替换已验证的研究资源，所有预检通过后才更新帧和修订。
    pub fn replace_research_context(
        &mut self,
        snapshot: Arc<SearchSnapshot>,
        search_config: cloudleaf_search::Config,
        research: Arc<ResearchLanguageSnapshot>,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "当前事务未完成，不能更新语言资源",
            ));
        }
        if self.revision == u64::MAX || search_config.output_k > self.config.max_candidates {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "修订号或候选预算无效",
            ));
        }
        let current = self
            .sentence
            .as_ref()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "非整句后端"))?;
        let character = if search_config.ranker == cloudleaf_search::Ranker::CharacterBigram {
            research.character_for_pool()
        } else {
            None
        };
        let mut replacement =
            sentence::SentenceBackend::configured(snapshot, search_config, character, None)?
                .with_research(research)?;
        replacement.set_scheme(current.scheme().clone());
        replacement.set_prefix_enabled(current.prefix_statistics().is_some());
        replacement.set_intersection_mode(current.intersection_mode());
        self.sentence = Some(replacement);
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    pub fn reconfigure_search(
        &mut self,
        search_config: cloudleaf_search::Config,
        language: Option<Arc<LanguageSnapshot>>,
        left_word: Option<String>,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "当前事务未完成，不能切换评分模型",
            ));
        }
        if self.revision == u64::MAX || search_config.output_k > self.config.max_candidates {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "修订号或候选预算无效",
            ));
        }
        let current = self
            .sentence
            .as_ref()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "当前不是整句实验后端"))?;
        self.sentence = Some(current.reconfigured(search_config, language, left_word)?);
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    pub fn search_cache_statistics(&self) -> Option<cloudleaf_search::TransitionCacheStatistics> {
        self.sentence
            .as_ref()
            .map(sentence::SentenceBackend::cache_statistics)
    }

    pub fn search_cache_capacity_bytes(&self) -> usize {
        self.sentence
            .as_ref()
            .map_or(0, |_| cloudleaf_search::TransitionCache::capacity_bytes())
    }

    pub fn set_search_cache_enabled(&mut self, enabled: bool) {
        if let Some(backend) = &mut self.sentence {
            backend.set_cache_enabled(enabled);
        }
    }

    /// 仅用于显式研究，启停不改变任何可见候选或当前修订。
    pub fn set_prefix_interpretation_enabled(&mut self, enabled: bool) {
        if let Some(backend) = &mut self.sentence {
            backend.set_prefix_enabled(enabled);
        }
    }

    pub fn prefix_interpretation_statistics(
        &self,
    ) -> Option<cloudleaf_pinyin::PrefixCacheStatistics> {
        self.sentence
            .as_ref()
            .and_then(sentence::SentenceBackend::prefix_statistics)
    }

    /// 显式研究交集；资源位不足时按现有方式重算，不更改候选、修订或提交状态。
    pub fn set_intersection_research_mode(
        &mut self,
        mode: Option<cloudleaf_search::IntersectionMode>,
    ) {
        if let Some(backend) = &mut self.sentence {
            backend.set_intersection_mode(mode);
        }
    }

    pub fn intersection_research_statistics(
        &self,
    ) -> Option<cloudleaf_search::IntersectionCacheStatistics> {
        self.sentence
            .as_ref()
            .and_then(sentence::SentenceBackend::intersection_statistics)
    }

    pub fn search_capacity_bounds(&self) -> Option<SearchCapacityBounds> {
        self.sentence
            .as_ref()
            .map(sentence::SentenceBackend::capacity_bounds)
    }

    pub fn replacement_capacity_bounds(
        &self,
        snapshot: Arc<SearchSnapshot>,
        language: Option<Arc<LanguageSnapshot>>,
    ) -> Result<SearchCapacityBounds, CoreError> {
        self.sentence
            .as_ref()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "非整句后端"))?
            .resources(snapshot, language)
            .map(|b| b.capacity_bounds())
    }

    pub fn pinyin_scheme(&self) -> Option<&SchemeConfig> {
        self.sentence
            .as_ref()
            .map(sentence::SentenceBackend::scheme)
    }

    /// 平台双引擎先共同预检，再在所属线程内一次应用；不改变待确认事务。
    /// 有活动组合或待确认事务时由宿主保留设置，等待原输入状态正常收尾。
    pub fn idle_for_preferences(&self) -> bool {
        self.preedit.is_empty() && self.pending_commit.is_none() && self.failed_commit.is_none()
    }

    pub fn prepare_idle_resources(
        &mut self,
        snapshot: Arc<SearchSnapshot>,
        language: Option<Arc<LanguageSnapshot>>,
    ) -> Result<PreparedIdleResources<'_>, CoreError> {
        if !self.idle_for_preferences() || self.pending_selection.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "组合或提交尚未结束",
            ));
        }
        if self.revision == u64::MAX {
            return Err(CoreError::new(ErrorCode::InvalidInput, "输入修订号已耗尽"));
        }
        let replacement = self
            .sentence
            .as_ref()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "非整句后端"))?
            .idle_resources(snapshot, language)?;
        Ok(PreparedIdleResources {
            engine: self,
            replacement,
        })
    }

    pub fn prepare_idle_preferences(
        &mut self,
        preferences: InputConfig,
        scheme: SchemeConfig,
        mixed: bool,
    ) -> Result<PreparedIdleInput<'_>, CoreError> {
        self.prepare_idle_preferences_with_punctuation(preferences, scheme, mixed, self.punctuation)
    }

    pub fn prepare_idle_preferences_with_punctuation(
        &mut self,
        preferences: InputConfig,
        scheme: SchemeConfig,
        mixed: bool,
        punctuation: PunctuationMode,
    ) -> Result<PreparedIdleInput<'_>, CoreError> {
        if !self.idle_for_preferences() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "组合或提交尚未结束",
            ));
        }
        self.validate_scheme_config(&scheme)?;
        if !(1..=9).contains(&preferences.page_size)
            || preferences.page_size > preferences.max_candidates
        {
            return Err(CoreError::new(ErrorCode::InvalidConfig, "候选分页设置无效"));
        }
        self.sentence
            .as_ref()
            .expect("已预检搜索后端")
            .validate_output_limit(preferences.max_candidates)?;
        Ok(PreparedIdleInput {
            engine: self,
            preferences,
            scheme,
            mixed,
            punctuation,
        })
    }

    pub fn validate_scheme_config(&self, scheme: &SchemeConfig) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "事务未完成，不能切换输入方案",
            ));
        }
        if self.revision == u64::MAX || self.sentence.is_none() {
            return Err(CoreError::new(
                ErrorCode::InvalidConfig,
                "当前后端或修订号不支持输入方案",
            ));
        }
        scheme.validate()
    }

    pub fn reconfigure_scheme(&mut self, scheme: SchemeConfig) -> Result<(), CoreError> {
        self.validate_scheme_config(&scheme)?;
        self.sentence.as_mut().unwrap().set_scheme(scheme);
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    pub fn mixed_input_enabled(&self) -> bool {
        self.mixed_input
    }

    pub fn validate_mixed_input(&self, _enabled: bool) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "事务未完成，不能切换自动混排",
            ));
        }
        if self.revision == u64::MAX {
            return Err(CoreError::new(ErrorCode::InvalidInput, "输入修订号已耗尽"));
        }
        Ok(())
    }

    pub fn reconfigure_mixed_input(&mut self, enabled: bool) -> Result<(), CoreError> {
        self.validate_mixed_input(enabled)?;
        if self.mixed_input == enabled {
            return Ok(());
        }
        self.mixed_input = enabled;
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    /// 未确定的提交先由原事务收尾，不能通过换词典解除失败保护。
    pub fn replace_search_snapshot(
        &mut self,
        snapshot: Arc<SearchSnapshot>,
    ) -> Result<(), CoreError> {
        if self.pending_commit.is_some() || self.failed_commit.is_some() {
            return Err(CoreError::new(
                ErrorCode::CommitPending,
                "当前事务未完成，不能切换词典",
            ));
        }
        if self.revision == u64::MAX {
            return Err(CoreError::new(ErrorCode::InvalidInput, "输入修订号已耗尽"));
        }
        let backend = self
            .sentence
            .as_mut()
            .ok_or_else(|| CoreError::new(ErrorCode::InvalidConfig, "当前不是整句实验后端"))?;
        backend.replace_snapshot(snapshot)?;
        let inactive = self.state == InputState::Inactive;
        self.refresh();
        if inactive {
            self.state = InputState::Inactive;
        }
        Ok(())
    }

    /// 读取当前输入上下文身份，无需复制候选帧。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 返回独立的显示快照；候选索引指向完整候选数组。
    pub fn frame(&self) -> InputFrame {
        InputFrame {
            state: self.state,
            mode: self.mode,
            revision: self.revision,
            preedit: self.preedit.clone(),
            cursor: self.cursor,
            candidates: self.candidates.clone(),
            highlighted: self.highlighted,
            page_start: self.page_start,
            page_size: self.config.page_size,
        }
    }

    /// 最近一次失败请求供宿主提示或显式恢复；不得自动重发。
    ///
    /// 失败后普通按键暂停处理，直到宿主明确重试或取消，记录不会写入日志。
    pub fn failed_commit(&self) -> Option<&CommitRequest> {
        self.failed_commit.as_ref()
    }

    /// 预判不执行handle、不解析词典、不生成快照；系统修饰键由平台先行过滤。
    pub fn key_disposition(&self, key: Key) -> KeyDisposition {
        use KeyDisposition::{Blocked, Handle, PassThrough};
        if self.revision == u64::MAX {
            return Blocked(ErrorCode::InvalidInput);
        }
        if self.state == InputState::Inactive {
            return PassThrough;
        }
        if key == Key::Escape && (self.pending_commit.is_some() || self.failed_commit.is_some()) {
            return Handle;
        }
        if self.pending_commit.is_some() {
            return Blocked(ErrorCode::CommitPending);
        }
        if self.failed_commit.is_some() {
            return Blocked(ErrorCode::CommitFailed);
        }
        if self.mode == InputMode::English {
            return PassThrough;
        }
        let composing = !self.preedit.is_empty();
        let handle_composition = if composing { Handle } else { PassThrough };
        let disposition = match key {
            Key::Char(' ' | '\n') | Key::Space | Key::Enter => handle_composition,
            Key::Char(character) if self.buffers_character(character) => {
                if self.preedit.len() >= cloudleaf_pinyin::MAX_INPUT_LEN {
                    Blocked(ErrorCode::InputTooLong)
                } else {
                    Handle
                }
            }
            Key::Char(character) if character.is_control() => Blocked(ErrorCode::InvalidInput),
            Key::Char(character) if self.commit_punctuation(character).is_some() => Handle,
            Key::Char(_) | Key::Backspace | Key::Escape | Key::Left | Key::Right => {
                handle_composition
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                if self.candidates.is_empty() {
                    PassThrough
                } else {
                    Handle
                }
            }
        };
        // 提交序号耗尽时，仅阻止会创建提交的键；光标编辑和取消仍可执行。
        let creates_commit = match key {
            Key::Char(' ' | '\n') | Key::Space | Key::Enter => composing,
            Key::Char(character) if self.buffers_character(character) => false,
            Key::Char(character) if character.is_control() => false,
            Key::Char(character) => composing || self.commit_punctuation(character).is_some(),
            _ => false,
        };
        if disposition == Handle && creates_commit && self.next_commit_id == u64::MAX {
            Blocked(ErrorCode::InvalidInput)
        } else {
            disposition
        }
    }

    /// 鼠标/无障碍选择必须绑定当前帧，不允许平台提交显示缓存中的旧文本。
    pub fn select_candidate(&mut self, revision: u64, id: &str) -> EventResult {
        let error = if self.pending_commit.is_some() {
            Some(ErrorCode::CommitPending)
        } else if self.failed_commit.is_some() {
            Some(ErrorCode::CommitFailed)
        } else if self.revision == u64::MAX || self.state == InputState::Inactive {
            Some(ErrorCode::InvalidInput)
        } else if revision != self.revision {
            Some(ErrorCode::StaleCandidate)
        } else {
            None
        };
        if let Some(code) = error {
            return self.result(
                false,
                None,
                Some(CoreError::new(code, "候选选择不属于当前可提交帧")),
            );
        }
        let Some(candidate) = self.candidates.iter().find(|candidate| candidate.id == id) else {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::UnknownCandidate,
                    "候选标识不存在",
                )),
            );
        };
        let index = self
            .candidates
            .iter()
            .position(|c| c.id == candidate.id)
            .unwrap();
        self.begin_candidate_commit(index)
    }

    /// 显式提交当前原始组合及字面后缀，保留拼写和标点，不产生候选学习。
    pub fn confirm_literal(&mut self, revision: u64, suffix: &str) -> EventResult {
        let error = if self.pending_commit.is_some() {
            Some(ErrorCode::CommitPending)
        } else if self.failed_commit.is_some() {
            Some(ErrorCode::CommitFailed)
        } else if self.state == InputState::Inactive || self.revision >= u64::MAX - 1 {
            Some(ErrorCode::InvalidInput)
        } else if revision != self.revision {
            Some(ErrorCode::StaleCandidate)
        } else if suffix.len() > MAX_LITERAL_COMMIT_BYTES - self.preedit.len() {
            Some(ErrorCode::InputTooLong)
        } else if (self.preedit.is_empty() && suffix.is_empty())
            || suffix.chars().any(char::is_control)
        {
            Some(ErrorCode::InvalidInput)
        } else {
            None
        };
        if let Some(code) = error {
            return self.result(
                false,
                None,
                Some(CoreError::new(code, "原文不属于当前可提交帧或超出文本边界")),
            );
        }
        let mut text = self.preedit.clone();
        text.push_str(suffix);
        self.begin_commit(text)
    }

    /// 实际引擎与投影引擎须在创建提交前各自完成只读预检。
    pub fn confirm_failed_original(&mut self, id: u64) -> EventResult {
        if self.failed_commit.as_ref().map(|request| request.id) != Some(id)
            || self.preedit.is_empty()
            || self.pending_commit.is_some()
        {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::StaleCommit,
                    "原文恢复不属于当前失败事务",
                )),
            );
        }
        self.begin_commit(self.preedit.clone())
    }

    pub fn validate_translation(&self, revision: u64, text: &str) -> Result<(), CoreError> {
        let error = if self.pending_commit.is_some() {
            Some(ErrorCode::CommitPending)
        } else if self.failed_commit.is_some() {
            Some(ErrorCode::CommitFailed)
        } else if self.state == InputState::Inactive
            || self.revision >= u64::MAX - 1
            || self.next_commit_id == u64::MAX
        {
            Some(ErrorCode::InvalidInput)
        } else if revision != self.revision {
            Some(ErrorCode::StaleCandidate)
        } else if text.len() > MAX_TRANSLATION_COMMIT_BYTES {
            Some(ErrorCode::InputTooLong)
        } else if text.trim().is_empty()
            || text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
        {
            Some(ErrorCode::InvalidInput)
        } else {
            None
        };
        error.map_or(Ok(()), |code| {
            Err(CoreError::new(code, "译文不属于当前可提交帧或超出文本边界"))
        })
    }

    /// 显式确认当前译文。调用者须先核对翻译任务及会话拥有者。
    ///
    /// 这条提交复用宿主回执，但不会产生学习所需的候选选中凭据。
    pub fn confirm_translation(&mut self, revision: u64, text: &str) -> EventResult {
        if let Err(error) = self.validate_translation(revision, text) {
            return self.result(false, None, Some(error));
        }
        let result = self.begin_commit(text.to_owned());
        self.translation_commit_id = result.commit.as_ref().map(|request| request.id);
        result
    }

    pub fn validate_failed_translation(&self, id: u64) -> Result<(), CoreError> {
        if self.revision == u64::MAX
            || self.translation_commit_id != Some(id)
            || self.failed_commit.as_ref().map(|request| request.id) != Some(id)
        {
            return Err(CoreError::new(
                ErrorCode::StaleCommit,
                "当前没有相符的失败译文提交",
            ));
        }
        Ok(())
    }

    pub fn validate_translation_retry(&self, id: u64) -> Result<(), CoreError> {
        self.validate_failed_translation(id)?;
        if self.revision >= u64::MAX - 1 || self.next_commit_id == u64::MAX {
            return Err(CoreError::new(
                ErrorCode::InvalidInput,
                "提交序号已耗尽，需要新建输入上下文",
            ));
        }
        Ok(())
    }

    /// 只放弃宿主已明确 NotApplied 的译文，保留原始组合与候选。
    pub fn discard_failed_translation(&mut self, id: u64) -> Result<(), CoreError> {
        self.validate_failed_translation(id)?;
        self.failed_commit = None;
        self.translation_commit_id = None;
        self.advance_revision();
        Ok(())
    }

    /// 处理一个事件，不执行文件读写、网络访问或系统文本提交。
    ///
    /// `commit` 只在首次请求时返回。宿主应先执行该请求并确认成功或失败，
    /// 再分派下一按键；等待期间的普通按键返回 `CommitPending`，供宿主保留并重派。
    pub fn handle(&mut self, event: InputEvent) -> EventResult {
        // 耗尽后停止改变上下文，不能饱和后继续复用同一修订号。
        if self.revision == u64::MAX {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::InvalidInput,
                    "输入修订号已耗尽，需要新建输入上下文",
                )),
            );
        }
        match event {
            InputEvent::Activate => {
                if self.state == InputState::Inactive {
                    self.clear_context(InputState::Idle);
                }
                self.result(true, None, None)
            }
            InputEvent::Deactivate => {
                self.clear_context(InputState::Inactive);
                self.result(true, None, None)
            }
            InputEvent::FocusLost => {
                self.cancel();
                self.result(true, None, None)
            }
            InputEvent::SetMode(mode) => {
                if self.mode != mode {
                    self.cancel();
                    self.mode = mode;
                }
                self.result(true, None, None)
            }
            InputEvent::CommitSucceeded { id } => self.acknowledge_commit(id, true),
            InputEvent::CommitFailed { id } => self.acknowledge_commit(id, false),
            InputEvent::RetryCommit => self.retry_commit(),
            InputEvent::Key(key) => self.handle_key(key),
        }
    }

    fn handle_key(&mut self, key: Key) -> EventResult {
        if self.state == InputState::Inactive {
            return self.result(false, None, None);
        }

        // 取消始终使提交标识失效，迟到的确认不能影响下一轮输入。
        if key == Key::Escape && (self.pending_commit.is_some() || self.failed_commit.is_some()) {
            self.cancel();
            return self.result(true, None, None);
        }
        if self.pending_commit.is_some() {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::CommitPending,
                    "宿主必须先确认当前提交，再分派下一按键",
                )),
            );
        }
        if self.failed_commit.is_some() {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::CommitFailed,
                    "提交失败，需要显式重试或取消后再分派按键",
                )),
            );
        }
        if self.mode == InputMode::English {
            return self.result(false, None, None);
        }

        match key {
            Key::Char(' ') | Key::Space | Key::Char('\n') | Key::Enter => {
                if self.preedit.is_empty() {
                    self.result(false, None, None)
                } else if let Some(index) = self.highlighted {
                    let keep_space = self.mixed_input
                        && matches!(key, Key::Char(' ') | Key::Space)
                        && (self.mixed_trailing_literal
                            || mixed::is_literal(&self.candidates[index]));
                    self.begin_candidate_commit_with_space(index, keep_space)
                } else {
                    let mut text = self.preedit.clone();
                    if self.mixed_input && matches!(key, Key::Char(' ') | Key::Space) {
                        text.push(' ');
                    }
                    self.begin_commit(text)
                }
            }
            Key::Char(character) => self.handle_character(character),
            Key::Backspace => {
                if self.preedit.is_empty() {
                    return self.result(false, None, None);
                }
                if self.cursor > 0 {
                    self.failed_commit = None;
                    self.cursor -= 1;
                    self.preedit.remove(self.cursor);
                    self.refresh();
                }
                self.result(true, None, None)
            }
            Key::Escape => {
                if self.preedit.is_empty() {
                    self.result(false, None, None)
                } else {
                    self.cancel();
                    self.result(true, None, None)
                }
            }
            Key::Left | Key::Right => {
                if self.preedit.is_empty() {
                    return self.result(false, None, None);
                }
                let previous = self.cursor;
                self.cursor = if key == Key::Left {
                    self.cursor.saturating_sub(1)
                } else {
                    (self.cursor + 1).min(self.preedit.len())
                };
                if previous != self.cursor {
                    if let Some(backend) = &mut self.sentence {
                        backend.clear_prefix_cache();
                    }
                    self.advance_revision();
                }
                self.result(true, None, None)
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => self.navigate(key),
        }
    }

    fn shortcut(&self, character: char) -> Option<usize> {
        if self.mixed_input && !self.numeric_selection {
            return None;
        }
        let digit = character.to_digit(10)? as usize;
        if digit == 0 || !character.is_ascii_digit() {
            return None;
        }
        let index = self.page_start + digit - 1;
        let page_end = (self.page_start + self.config.page_size).min(self.candidates.len());
        (index < page_end).then_some(index)
    }

    fn buffers_character(&self, character: char) -> bool {
        if character.is_ascii_alphabetic() || (character == '\'' && !self.preedit.is_empty()) {
            return true;
        }
        if !self.mixed_input {
            return false;
        }
        if character.is_ascii_digit() {
            return self.shortcut(character).is_none();
        }
        if !character.is_ascii_punctuation() || self.preedit.is_empty() {
            return false;
        }
        matches!(character, '.' | ':')
            || chinese_punctuation(character).is_none()
            || self.mixed_has_literal
    }

    fn commit_punctuation(&self, character: char) -> Option<char> {
        if self.punctuation == PunctuationMode::Ascii && self.preedit.is_empty() {
            return None;
        }
        self.punctuation.output(character)
    }

    fn handle_character(&mut self, character: char) -> EventResult {
        if self.buffers_character(character) {
            if self.preedit.len() >= cloudleaf_pinyin::MAX_INPUT_LEN {
                return self.result(
                    false,
                    None,
                    Some(CoreError::new(
                        ErrorCode::InputTooLong,
                        "组合输入已达到长度上限",
                    )),
                );
            }
            self.failed_commit = None;
            self.preedit.insert(self.cursor, character);
            self.cursor += 1;
            self.refresh();
            return self.result(true, None, None);
        }

        if let Some(index) = self.shortcut(character) {
            return self.begin_candidate_commit(index);
        }

        if character.is_control() {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::InvalidInput,
                    "控制字符应由宿主转换为明确按键事件",
                )),
            );
        }

        if let Some(punctuation) = self.commit_punctuation(character) {
            let mut text = self.confirmed_text();
            text.push(punctuation);
            return self.begin_commit(text);
        }
        if self.preedit.is_empty() {
            self.result(false, None, None)
        } else {
            // 非快捷数字和未知字符保留原始拼音，不能静默吞掉字符。
            let mut text = self.preedit.clone();
            text.push(character);
            self.begin_commit(text)
        }
    }

    fn navigate(&mut self, key: Key) -> EventResult {
        let Some(current) = self.highlighted else {
            return self.result(false, None, None);
        };
        let newly_armed = self.mixed_input && !self.numeric_selection;
        if newly_armed {
            self.numeric_selection = true;
        }
        let last = self.candidates.len() - 1;
        let next = match key {
            Key::Up => current.saturating_sub(1),
            Key::Down => (current + 1).min(last),
            Key::PageUp => self.page_start.saturating_sub(self.config.page_size),
            Key::PageDown => (self.page_start + self.config.page_size)
                .min(last / self.config.page_size * self.config.page_size),
            _ => current,
        };
        if next != current {
            self.highlighted = Some(next);
            self.page_start = next / self.config.page_size * self.config.page_size;
        }
        if next != current || newly_armed {
            self.advance_revision();
        }
        self.result(true, None, None)
    }

    fn confirmed_text(&self) -> String {
        self.highlighted
            .and_then(|index| self.candidates.get(index))
            .map_or_else(|| self.preedit.clone(), |candidate| candidate.text.clone())
    }

    fn begin_commit(&mut self, text: String) -> EventResult {
        let Some(next_id) = self.next_commit_id.checked_add(1) else {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::InvalidInput,
                    "提交序号已耗尽，需要新建输入上下文",
                )),
            );
        };
        let request = CommitRequest {
            id: self.next_commit_id,
            text,
        };
        self.next_commit_id = next_id;
        self.failed_commit = None;
        self.translation_commit_id = None;
        self.pending_selection = None;
        self.pending_commit = Some(request.clone());
        self.state = InputState::Committing;
        self.advance_revision();
        self.result(true, Some(request), None)
    }

    fn begin_candidate_commit(&mut self, index: usize) -> EventResult {
        self.begin_candidate_commit_with_space(index, false)
    }

    fn begin_candidate_commit_with_space(&mut self, index: usize, keep_space: bool) -> EventResult {
        let candidate = &self.candidates[index];
        let id = candidate.id.clone();
        let evidence = self.search_diagnostic.as_ref().and_then(|d| {
            let path = d.paths.iter().find(|p| p.candidate_id == id)?;
            let backend = self.sentence.as_ref()?;
            if backend.is_experimental() {
                return None;
            }
            let (snapshot, _) = backend.snapshots();
            let entries = path
                .edges
                .iter()
                .map(|e| {
                    let entry = &snapshot.entries()[e.entry_index];
                    (
                        entry.id.clone(),
                        entry_fingerprint(&entry.text, &entry.pinyin),
                    )
                })
                .collect();
            Some(SelectionEvidence {
                commit_id: self.next_commit_id,
                revision: self.revision,
                candidate_id: id,
                snapshot_version: d.snapshot_version.clone(),
                model_version: d.model_version.clone(),
                scheme_version: d.scheme_version.clone(),
                entries,
            })
        });
        let mut text = candidate.text.clone();
        if keep_space {
            text.push(' ');
        }
        let result = self.begin_commit(text);
        if result.commit.is_some() {
            self.pending_selection = evidence;
        }
        result
    }

    fn acknowledge_commit(&mut self, id: u64, success: bool) -> EventResult {
        if self.pending_commit.as_ref().map(|request| request.id) != Some(id) {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::StaleCommit,
                    "提交确认不属于当前输入上下文",
                )),
            );
        }
        if success {
            self.clear_context(InputState::Idle);
            self.result(true, None, None)
        } else {
            self.failed_commit = self.pending_commit.take();
            self.state = self.composition_state();
            self.advance_revision();
            self.result(
                true,
                None,
                Some(CoreError::new(
                    ErrorCode::CommitFailed,
                    "目标应用未确认提交，已保留组合输入且不会自动重发",
                )),
            )
        }
    }

    fn retry_commit(&mut self) -> EventResult {
        if self.pending_commit.is_some() {
            return self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::CommitPending,
                    "当前提交仍在等待宿主确认",
                )),
            );
        }
        if let Some(failed) = self.failed_commit.as_ref() {
            let translation = self.translation_commit_id == Some(failed.id);
            let mut evidence = self.pending_selection.clone();
            let result = self.begin_commit(failed.text.clone());
            if let Some(request) = &result.commit {
                if translation {
                    self.translation_commit_id = Some(request.id);
                }
                if let Some(value) = &mut evidence {
                    value.commit_id = request.id;
                }
                self.pending_selection = evidence;
            }
            result
        } else {
            self.result(
                false,
                None,
                Some(CoreError::new(
                    ErrorCode::CommitFailed,
                    "当前上下文没有可重试的失败提交",
                )),
            )
        }
    }

    fn refresh(&mut self) {
        self.advance_revision();
        if let Some(backend) = &mut self.sentence {
            backend.clear_deep_preparation();
        }
        self.numeric_selection = false;
        self.mixed_has_literal = false;
        self.mixed_trailing_literal = false;
        self.candidates = if self.mixed_input && !self.preedit.is_empty() {
            let output = if let Some(backend) = &mut self.sentence {
                backend.query_mixed(
                    &self.preedit,
                    self.revision,
                    self.config.max_candidates,
                    self.punctuation,
                )
            } else {
                self.mixed_prototype_candidates()
            };
            self.search_diagnostic = output.diagnostic;
            self.mixed_has_literal = output.has_literal;
            self.mixed_trailing_literal = output.trailing_literal;
            output.candidates
        } else if let Some(backend) = &mut self.sentence {
            let (candidates, diagnostic) = backend.query(
                &self.preedit,
                self.revision,
                self.cursor == self.preedit.len(),
            );
            self.search_diagnostic = Some(diagnostic);
            candidates
        } else {
            cloudleaf_pinyin::parse(&self.preedit).map_or_else(
                |_| Vec::new(),
                |parsed| {
                    cloudleaf_candidate::generate(
                        &parsed,
                        &self.dictionary,
                        self.config.max_candidates,
                    )
                },
            )
        };
        let started = self
            .search_diagnostic
            .as_ref()
            .is_some_and(|d| d.timings.is_some())
            .then(std::time::Instant::now);
        self.highlighted = (!self.candidates.is_empty()).then_some(0);
        self.page_start = 0;
        self.state = self.composition_state();
        if let Some((timings, started)) = self
            .search_diagnostic
            .as_mut()
            .and_then(|d| d.timings.as_mut())
            .zip(started)
        {
            timings.publish_ns = started.elapsed().as_nanos();
        }
    }

    fn mixed_prototype_candidates(&self) -> mixed::Output {
        let (body, mark) = mixed::body_and_punctuation(&self.preedit, self.punctuation);
        if mixed::protected(&self.preedit)
            || !body
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'\'')
        {
            return mixed::Output::literal(&self.preedit, None);
        }
        let Ok(parsed) = cloudleaf_pinyin::parse(body) else {
            return mixed::Output::literal(&self.preedit, None);
        };
        let mut candidates =
            cloudleaf_candidate::generate(&parsed, &self.dictionary, self.config.max_candidates);
        if candidates.is_empty() {
            return mixed::Output::literal(&self.preedit, None);
        }
        if let Some(mark) = mark {
            mixed::with_punctuation(&self.preedit, mark, &mut candidates, &mut []);
        }
        if candidates.len() < self.config.max_candidates {
            candidates.push(mixed::raw_candidate(&self.preedit));
        }
        mixed::Output {
            candidates,
            diagnostic: None,
            has_literal: false,
            trailing_literal: false,
        }
    }

    fn composition_state(&self) -> InputState {
        if self.preedit.is_empty() {
            InputState::Idle
        } else if self.candidates.is_empty() {
            InputState::Composing
        } else {
            InputState::CandidatesVisible
        }
    }

    fn cancel(&mut self) {
        let next = if self.state == InputState::Inactive {
            InputState::Inactive
        } else {
            InputState::Idle
        };
        self.clear_context(next);
    }

    fn clear_context(&mut self, state: InputState) {
        if let Some(backend) = &mut self.sentence {
            backend.clear_cache();
        }
        self.preedit.clear();
        self.cursor = 0;
        self.candidates.clear();
        self.search_diagnostic = None;
        self.highlighted = None;
        self.page_start = 0;
        self.pending_commit = None;
        self.failed_commit = None;
        self.translation_commit_id = None;
        self.pending_selection = None;
        self.mixed_has_literal = false;
        self.mixed_trailing_literal = false;
        self.numeric_selection = false;
        self.state = state;
        self.advance_revision();
    }

    fn advance_revision(&mut self) {
        // handle 在进入前检查上限，每个事件至多增加一次修订号。
        self.revision += 1;
        if let Some(diagnostic) = &mut self.search_diagnostic {
            diagnostic.revision = self.revision;
        }
    }

    fn result(
        &self,
        handled: bool,
        commit: Option<CommitRequest>,
        error: Option<CoreError>,
    ) -> EventResult {
        EventResult {
            handled,
            frame: self.frame(),
            commit,
            error,
        }
    }
}

fn chinese_punctuation(character: char) -> Option<char> {
    match character {
        ',' => Some('，'),
        '.' => Some('。'),
        '?' => Some('？'),
        '!' => Some('！'),
        ':' => Some('：'),
        ';' => Some('；'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_engine() -> InputEngine {
        let mut tsv = String::from(
            "# cloudleaf-dictionary-v1\nid\tpinyin\ttext\tfrequency\tannotation\tsource\n",
        );
        for (index, text) in [
            "你", "尼", "泥", "拟", "逆", "倪", "妮", "腻", "匿", "霓", "溺",
        ]
        .iter()
        .enumerate()
        {
            tsv.push_str(&format!(
                "ni-{index:02}\tni\t{text}\t{}\tyou\tproject-test\n",
                100 - index,
            ));
        }
        tsv.push_str("hello\tni hao\t你好\t200\thello\tproject-test\n");
        let mut engine = InputEngine::new(Dictionary::from_tsv(&tsv).unwrap());
        engine.handle(InputEvent::Activate);
        engine
    }

    fn type_text(engine: &mut InputEngine, text: &str) {
        for character in text.chars() {
            let result = engine.handle(InputEvent::Key(Key::Char(character)));
            assert!(result.handled);
            assert!(result.error.is_none());
        }
    }

    fn key(engine: &mut InputEngine, key: Key) -> EventResult {
        engine.handle(InputEvent::Key(key))
    }

    #[test]
    fn activation_is_required_and_idempotent() {
        let mut engine = InputEngine::new(Dictionary::empty());
        assert!(!key(&mut engine, Key::Char('n')).handled);
        assert_eq!(engine.frame().state, InputState::Inactive);
        engine.handle(InputEvent::Activate);
        type_text(&mut engine, "ni");
        engine.handle(InputEvent::Activate);
        assert_eq!(engine.frame().preedit, "ni");
        engine.handle(InputEvent::Deactivate);
        assert_eq!(engine.frame().state, InputState::Inactive);
        assert!(engine.frame().preedit.is_empty());
    }

    #[test]
    fn space_and_enter_commit_once_without_extra_text_or_annotation() {
        for confirm_key in [Key::Space, Key::Enter] {
            let mut engine = new_engine();
            type_text(&mut engine, "nihao");
            let result = key(&mut engine, confirm_key);
            assert!(result.handled);
            assert_eq!(result.frame.state, InputState::Committing);
            assert_eq!(result.frame.preedit, "nihao");
            let request = result.commit.unwrap();
            assert_eq!(request.text, "你好");
            let repeated = key(&mut engine, confirm_key);
            assert!(!repeated.handled);
            assert!(repeated.commit.is_none());
            assert_eq!(repeated.error.unwrap().code, ErrorCode::CommitPending);
            let accepted = engine.handle(InputEvent::CommitSucceeded { id: request.id });
            assert_eq!(accepted.frame.state, InputState::Idle);
            assert!(accepted.frame.preedit.is_empty());
            assert!(accepted.frame.candidates.is_empty());
            assert!(!key(&mut engine, confirm_key).handled);
        }
    }

    #[test]
    fn no_dictionary_or_no_match_falls_back_to_exact_raw_input() {
        for dictionary in [
            Dictionary::empty(),
            Dictionary::from_tsv(cloudleaf_dictionary::PROTOTYPE_TSV).unwrap(),
        ] {
            let mut engine = InputEngine::new(dictionary);
            engine.handle(InputEvent::Activate);
            type_text(&mut engine, "Zzzq");
            let result = key(&mut engine, Key::Enter);
            assert_eq!(result.commit.unwrap().text, "Zzzq");
            assert!(result.handled);
        }
    }

    #[test]
    fn cursor_edits_and_backspace_operate_before_the_cursor() {
        let mut engine = new_engine();
        type_text(&mut engine, "nhao");
        for _ in 0..3 {
            key(&mut engine, Key::Left);
        }
        type_text(&mut engine, "i");
        assert_eq!(engine.frame().preedit, "nihao");
        assert_eq!(engine.frame().cursor, 2);
        assert_eq!(engine.frame().candidates[0].text, "你好");
        key(&mut engine, Key::Backspace);
        assert_eq!(engine.frame().preedit, "nhao");
        assert_eq!(engine.frame().cursor, 1);
        key(&mut engine, Key::Left);
        assert!(key(&mut engine, Key::Backspace).handled);
        assert_eq!(engine.frame().preedit, "nhao");
        for _ in 0..8 {
            key(&mut engine, Key::Right);
        }
        for _ in 0..4 {
            key(&mut engine, Key::Backspace);
        }
        assert_eq!(engine.frame().state, InputState::Idle);
        assert!(!key(&mut engine, Key::Backspace).handled);
    }

    #[test]
    fn selection_and_page_numbering_are_bounded_to_current_page() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        assert_eq!(engine.frame().highlighted, Some(0));
        key(&mut engine, Key::PageDown);
        assert_eq!(engine.frame().page_start, 5);
        assert_eq!(engine.frame().highlighted, Some(5));
        let result = key(&mut engine, Key::Char('2'));
        assert_eq!(result.commit.unwrap().text, "妮");

        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        key(&mut engine, Key::PageDown);
        key(&mut engine, Key::PageDown);
        assert_eq!(engine.frame().page_start, 10);
        assert_eq!(engine.frame().highlighted, Some(10));
        key(&mut engine, Key::Down);
        assert_eq!(engine.frame().highlighted, Some(10));
        let result = key(&mut engine, Key::Char('2'));
        assert_eq!(result.commit.unwrap().text, "ni2");
    }

    #[test]
    fn unavailable_digit_and_zero_preserve_raw_text_and_character() {
        for digit in ['0', '6', '9'] {
            let mut engine = new_engine();
            type_text(&mut engine, "ni");
            let result = key(&mut engine, Key::Char(digit));
            assert_eq!(result.commit.unwrap().text, format!("ni{digit}"));
        }
        let mut engine = new_engine();
        assert!(!key(&mut engine, Key::Char('1')).handled);
        type_text(&mut engine, "zz");
        assert_eq!(key(&mut engine, Key::Char('1')).commit.unwrap().text, "zz1");
    }

    #[test]
    fn navigation_crosses_pages_and_clamps_at_both_ends() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        key(&mut engine, Key::PageDown);
        key(&mut engine, Key::PageDown);
        key(&mut engine, Key::PageUp);
        assert_eq!(engine.frame().highlighted, Some(5));
        assert_eq!(engine.frame().page_start, 5);
        key(&mut engine, Key::Up);
        assert_eq!(engine.frame().highlighted, Some(4));
        assert_eq!(engine.frame().page_start, 0);
        for _ in 0..20 {
            key(&mut engine, Key::Up);
        }
        key(&mut engine, Key::PageUp);
        assert_eq!(engine.frame().highlighted, Some(0));
        assert_eq!(engine.frame().page_start, 0);
        for _ in 0..20 {
            key(&mut engine, Key::Down);
        }
        key(&mut engine, Key::PageDown);
        assert_eq!(engine.frame().highlighted, Some(10));
        assert_eq!(engine.frame().page_start, 10);
    }

    #[test]
    fn punctuation_uses_selected_candidate_and_unknown_unicode_keeps_raw() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        key(&mut engine, Key::Down);
        assert_eq!(
            key(&mut engine, Key::Char(',')).commit.unwrap().text,
            "尼，"
        );
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        assert_eq!(
            key(&mut engine, Key::Char('🙂')).commit.unwrap().text,
            "ni🙂"
        );
        let mut engine = new_engine();
        assert_eq!(key(&mut engine, Key::Char('.')).commit.unwrap().text, "。");
    }

    #[test]
    fn cancel_focus_loss_deactivation_and_mode_switch_clear_old_context() {
        for event in [
            InputEvent::Key(Key::Escape),
            InputEvent::FocusLost,
            InputEvent::Deactivate,
            InputEvent::SetMode(InputMode::English),
        ] {
            let mut engine = new_engine();
            type_text(&mut engine, "ni");
            let pending = key(&mut engine, Key::Space).commit.unwrap();
            let result = engine.handle(event);
            assert!(result.frame.preedit.is_empty());
            assert!(result.frame.candidates.is_empty());
            assert!(result.commit.is_none());
            let stale = engine.handle(InputEvent::CommitSucceeded { id: pending.id });
            assert_eq!(stale.error.unwrap().code, ErrorCode::StaleCommit);
            assert!(stale.frame.preedit.is_empty());
        }
    }

    #[test]
    fn stale_confirmation_cannot_clear_new_composition_or_new_request() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        let first = key(&mut engine, Key::Space).commit.unwrap();
        key(&mut engine, Key::Escape);
        type_text(&mut engine, "nihao");
        let before = engine.frame();
        let stale = engine.handle(InputEvent::CommitFailed { id: first.id });
        assert_eq!(stale.error.unwrap().code, ErrorCode::StaleCommit);
        assert_eq!(stale.frame.preedit, before.preedit);
        assert_eq!(stale.frame.revision, before.revision);
        let second = key(&mut engine, Key::Enter).commit.unwrap();
        assert_ne!(first.id, second.id);
        let stale = engine.handle(InputEvent::CommitSucceeded { id: first.id });
        assert_eq!(stale.frame.state, InputState::Committing);
        engine.handle(InputEvent::CommitSucceeded { id: second.id });
        assert_eq!(engine.frame().state, InputState::Idle);
    }

    #[test]
    fn failed_commit_preserves_selection_and_complete_failed_request() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        key(&mut engine, Key::Down);
        let request = key(&mut engine, Key::Char('!')).commit.unwrap();
        let result = engine.handle(InputEvent::CommitFailed { id: request.id });
        assert_eq!(result.error.unwrap().code, ErrorCode::CommitFailed);
        assert!(result.commit.is_none());
        assert_eq!(result.frame.preedit, "ni");
        assert_eq!(result.frame.highlighted, Some(1));
        assert_eq!(result.frame.state, InputState::CandidatesVisible);
        assert_eq!(engine.failed_commit().unwrap().text, "尼！");
        let rejected = key(&mut engine, Key::Char('h'));
        assert!(!rejected.handled);
        assert_eq!(rejected.error.unwrap().code, ErrorCode::CommitFailed);
        assert_eq!(rejected.frame.preedit, "ni");
        assert_eq!(engine.failed_commit().unwrap().text, "尼！");
        let enter = key(&mut engine, Key::Enter);
        assert!(!enter.handled);
        assert!(enter.commit.is_none());
        let retry = engine.handle(InputEvent::RetryCommit).commit.unwrap();
        assert_eq!(retry.text, "尼！");
        assert_ne!(retry.id, request.id);
        assert!(engine.failed_commit().is_none());
        let stale = engine.handle(InputEvent::CommitSucceeded { id: request.id });
        assert_eq!(stale.error.unwrap().code, ErrorCode::StaleCommit);
        assert_eq!(stale.frame.state, InputState::Committing);
        engine.handle(InputEvent::CommitSucceeded { id: retry.id });
        assert_eq!(engine.frame().state, InputState::Idle);
    }

    #[test]
    fn punctuation_only_failure_remains_recoverable_until_explicit_cancel() {
        let mut engine = new_engine();
        let first = key(&mut engine, Key::Char('.')).commit.unwrap();
        engine.handle(InputEvent::CommitFailed { id: first.id });
        assert_eq!(engine.failed_commit().unwrap().text, "。");
        assert!(!key(&mut engine, Key::Char('n')).handled);
        assert!(key(&mut engine, Key::Escape).handled);
        assert!(engine.failed_commit().is_none());
        type_text(&mut engine, "ni");
        assert_eq!(engine.frame().candidates[0].text, "你");
        let retry = engine.handle(InputEvent::RetryCommit);
        assert!(!retry.handled);
        assert!(retry.commit.is_none());
        assert_eq!(retry.error.unwrap().code, ErrorCode::CommitFailed);
        assert_eq!(retry.frame.preedit, "ni");
    }

    #[test]
    fn english_mode_and_idle_system_keys_are_passed_through() {
        let mut engine = new_engine();
        for pass_key in [
            Key::Enter,
            Key::Space,
            Key::Backspace,
            Key::Escape,
            Key::Left,
            Key::Up,
        ] {
            assert!(!key(&mut engine, pass_key).handled);
        }
        type_text(&mut engine, "ni");
        engine.handle(InputEvent::SetMode(InputMode::English));
        for pass_key in [Key::Char('A'), Key::Char(','), Key::Space, Key::Enter] {
            let result = key(&mut engine, pass_key);
            assert!(!result.handled);
            assert!(result.commit.is_none());
            assert!(result.frame.preedit.is_empty());
        }
        engine.handle(InputEvent::SetMode(InputMode::Chinese));
        type_text(&mut engine, "ni");
        assert_eq!(engine.frame().candidates[0].text, "你");
    }

    #[test]
    fn overlong_input_and_control_character_do_not_mutate_composition() {
        let mut engine = InputEngine::new(Dictionary::empty());
        engine.handle(InputEvent::Activate);
        type_text(&mut engine, &"q".repeat(cloudleaf_pinyin::MAX_INPUT_LEN));
        let previous = engine.frame();
        let rejected = key(&mut engine, Key::Char('a'));
        assert!(!rejected.handled);
        assert_eq!(rejected.error.unwrap().code, ErrorCode::InputTooLong);
        assert_eq!(rejected.frame.preedit, previous.preedit);
        assert_eq!(rejected.frame.revision, previous.revision);
        let control = key(&mut engine, Key::Char('\0'));
        assert_eq!(control.error.unwrap().code, ErrorCode::InvalidInput);
        assert_eq!(control.frame.preedit, previous.preedit);
    }

    #[test]
    fn text_change_resets_highlight_and_page_to_current_candidates() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        key(&mut engine, Key::PageDown);
        key(&mut engine, Key::PageDown);
        let revision = engine.frame().revision;
        type_text(&mut engine, "hao");
        let frame = engine.frame();
        assert!(frame.revision > revision);
        assert_eq!(frame.page_start, 0);
        assert_eq!(frame.highlighted, Some(0));
        assert_eq!(frame.candidates.len(), 1);
        assert_eq!(frame.candidates[0].text, "你好");
    }

    #[test]
    fn deterministic_mixed_events_preserve_state_invariants() {
        let mut engine = new_engine();
        let mut seed = 0x1234_5678_u64;
        let mut pending_id = None;
        for _ in 0..2_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let event = match seed % 21 {
                0 => InputEvent::FocusLost,
                1 => InputEvent::Deactivate,
                2 => InputEvent::Activate,
                3 => InputEvent::SetMode(InputMode::English),
                4 => InputEvent::SetMode(InputMode::Chinese),
                5 => InputEvent::Key(Key::Escape),
                6 => InputEvent::Key(Key::Backspace),
                7 => InputEvent::Key(Key::Left),
                8 => InputEvent::Key(Key::Right),
                9 => InputEvent::Key(Key::Down),
                10 => InputEvent::Key(Key::PageDown),
                11 => InputEvent::Key(Key::Enter),
                12 => InputEvent::Key(Key::Char('2')),
                13 => InputEvent::Key(Key::Char(',')),
                14 => InputEvent::CommitSucceeded {
                    id: pending_id.unwrap_or(0),
                },
                15 => InputEvent::CommitFailed {
                    id: pending_id.unwrap_or(0),
                },
                16 => InputEvent::RetryCommit,
                _ => InputEvent::Key(Key::Char(
                    ['n', 'i', 'h', 'a', 'o'][(seed as usize >> 8) % 5],
                )),
            };
            let result = engine.handle(event);
            if let Some(request) = result.commit {
                pending_id = Some(request.id);
            }
            let frame = result.frame;
            assert!(frame.preedit.is_ascii());
            assert!(frame.preedit.len() <= cloudleaf_pinyin::MAX_INPUT_LEN);
            assert!(frame.cursor <= frame.preedit.len());
            assert!(frame.candidates.len() <= MAX_CANDIDATES);
            assert!(
                frame
                    .highlighted
                    .is_none_or(|index| index < frame.candidates.len())
            );
            if let Some(index) = frame.highlighted {
                assert!((frame.page_start..frame.page_start + frame.page_size).contains(&index));
            }
            if matches!(frame.state, InputState::Inactive | InputState::Idle) {
                assert!(frame.preedit.is_empty());
                assert!(frame.candidates.is_empty());
                assert!(frame.highlighted.is_none());
            }
            if frame.state == InputState::CandidatesVisible {
                assert!(!frame.preedit.is_empty());
                assert!(!frame.candidates.is_empty());
            }
        }
    }

    #[test]
    fn exhausted_revision_or_commit_ids_are_not_reused() {
        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        engine.revision = u64::MAX - 1;
        let final_revision = key(&mut engine, Key::Left);
        assert_eq!(final_revision.frame.revision, u64::MAX);
        let before = engine.frame();
        let exhausted = key(&mut engine, Key::Right);
        assert!(!exhausted.handled);
        assert!(exhausted.commit.is_none());
        assert_eq!(exhausted.error.unwrap().code, ErrorCode::InvalidInput);
        assert_eq!(exhausted.frame, before);

        let mut engine = new_engine();
        type_text(&mut engine, "ni");
        engine.next_commit_id = u64::MAX - 1;
        let final_commit = key(&mut engine, Key::Enter).commit.unwrap();
        assert_eq!(final_commit.id, u64::MAX - 1);
        engine.handle(InputEvent::CommitSucceeded {
            id: final_commit.id,
        });
        type_text(&mut engine, "ni");
        let before = engine.frame();
        assert_eq!(
            engine.key_disposition(Key::Enter),
            KeyDisposition::Blocked(ErrorCode::InvalidInput)
        );
        assert_eq!(engine.key_disposition(Key::Left), KeyDisposition::Handle);
        assert_eq!(
            engine.key_disposition(Key::Char('a')),
            KeyDisposition::Handle
        );
        assert_eq!(engine.frame(), before);
        let exhausted = key(&mut engine, Key::Enter);
        assert!(!exhausted.handled);
        assert!(exhausted.commit.is_none());
        assert_eq!(exhausted.error.unwrap().code, ErrorCode::InvalidInput);
        assert_eq!(exhausted.frame, before);
    }
}

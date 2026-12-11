use super::{Host, InputFrame, LocalHost};
use cloudleaf_settings::{
    InputPreferences, InputSettingsStatus, LoadedInputPreferences, RuntimeSettingsReason as Reason,
    RuntimeSettingsStatus as State, RuntimeSettingsWatch,
};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(in crate::native::session) struct Runtime {
    watch: RuntimeSettingsWatch,
    active: InputPreferences,
    pending: Option<InputPreferences>,
    observed_revision: Option<u64>,
    generation: u64,
    status: State,
    reason: Option<Reason>,
    accepts_default: bool,
    dictionary_version: Option<String>,
    dirty: bool,
    owner_heartbeat: Option<Instant>,
}

impl Runtime {
    pub(in crate::native::session) fn start(
        directory: PathBuf,
        loaded: LoadedInputPreferences,
    ) -> io::Result<Self> {
        let watch = RuntimeSettingsWatch::start(directory)?;
        Ok(Self::with_watch(watch, loaded, false))
    }

    pub(in crate::native::session) fn start_native(
        directory: PathBuf,
        host_id: String,
        owner: std::sync::Arc<crate::native::owner_cleanup::OwnerThreadProof>,
    ) -> io::Result<Self> {
        let watch =
            RuntimeSettingsWatch::start_for_host(directory, host_id, move || owner.exited())?;
        Ok(Self::with_watch(
            watch,
            LoadedInputPreferences {
                settings: InputPreferences::default(),
                status: InputSettingsStatus::DefaultMissing,
            },
            true,
        ))
    }

    fn with_watch(
        watch: RuntimeSettingsWatch,
        loaded: LoadedInputPreferences,
        native: bool,
    ) -> Self {
        let accepts_default = loaded.status == InputSettingsStatus::DefaultMissing;
        Self {
            watch,
            active: loaded.settings,
            pending: None,
            observed_revision: None,
            generation: 1,
            status: State::Applied,
            reason: None,
            accepts_default,
            dictionary_version: None,
            dirty: true,
            owner_heartbeat: native.then(Instant::now),
        }
    }

    fn reject(&mut self, reason: Reason) {
        self.pending = None;
        self.status = State::Rejected;
        self.reason = Some(reason);
    }

    fn observe(&mut self, loaded: LoadedInputPreferences) {
        self.pending = None;
        self.observed_revision = None;
        if loaded.status != InputSettingsStatus::Current {
            if self.accepts_default && loaded.status == InputSettingsStatus::DefaultMissing {
                self.status = State::Applied;
                self.reason = None;
            } else {
                self.reject(Reason::RecoveredFile);
            }
            return;
        }
        self.accepts_default = false;
        let preferences = loaded.settings;
        if preferences == self.active {
            self.status = State::Applied;
            self.reason = None;
        } else {
            self.observed_revision = Some(preferences.revision);
            if preferences.revision > self.active.revision {
                self.pending = Some(preferences);
                self.status = State::Deferred;
                self.reason = Some(Reason::CompositionOrCommit);
            } else {
                self.reject(Reason::StaleRevision);
            }
        }
    }

    pub(in crate::native::session) fn tick(&mut self, local: &LocalHost) -> Option<InputFrame> {
        self.tick_host(&local.host, false, |revision| {
            local.set_deep_preferences_revision(revision)
        })
    }

    pub(in crate::native::session) fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.watch.stop()
    }

    pub(in crate::native::session) fn active_revision(&self) -> u64 {
        self.active.revision
    }

    pub(in crate::native::session) fn candidate_presentation(
        &self,
    ) -> super::CandidatePresentation {
        // 关闭说明不能因为当前候选组合需要保留而延后。
        let settings = self.pending.as_ref().unwrap_or(&self.active);
        super::CandidatePresentation {
            annotations: settings.candidate_annotations,
            definitions: settings.candidate_definitions,
            definition_generation: self.watch.definition_source_generation(),
        }
    }

    pub(in crate::native::session) fn translation_shortcuts(
        &self,
    ) -> cloudleaf_settings::TranslationShortcuts {
        self.active.translation_shortcuts
    }

    pub(in crate::native::session) fn tick_host(
        &mut self,
        host: &Host,
        blocked: bool,
        before_apply: impl FnOnce(u64),
    ) -> Option<InputFrame> {
        if let Some(update) = self.watch.poll() {
            self.dirty = true;
            match update {
                Ok(loaded) => self.observe(loaded),
                Err(_) => {
                    self.observed_revision = None;
                    self.reject(Reason::InvalidFile);
                }
            }
        }
        let attempt = if blocked {
            None
        } else {
            self.pending
                .as_ref()
                .map(|preferences| apply_host(host, preferences, before_apply))
        };
        let frame = match attempt {
            Some(Ok(Some(frame))) => {
                self.active = self.pending.take().expect("本次待应用配置仍存在");
                self.observed_revision = None;
                self.generation += 1;
                self.status = State::Applied;
                self.reason = None;
                self.dirty = true;
                Some(frame)
            }
            Some(Err(reason)) => {
                self.reject(reason);
                self.dirty = true;
                None
            }
            _ => None,
        };
        let engine = host.engine.borrow();
        let dictionary_version = engine.search_snapshot_version();
        if self.dictionary_version.as_deref() != dictionary_version {
            self.dictionary_version = dictionary_version.map(str::to_owned);
            self.dirty = true;
        }
        let heartbeat = self
            .owner_heartbeat
            .is_some_and(|last| last.elapsed() >= Duration::from_secs(4));
        if self.dirty || heartbeat {
            self.dirty = !self.watch.publish(
                self.generation,
                &self.active,
                self.dictionary_version.as_deref(),
                self.observed_revision,
                self.status,
                self.reason,
            );
            if !self.dirty
                && let Some(last) = &mut self.owner_heartbeat
            {
                *last = Instant::now();
            }
        }
        frame
    }
}

pub(in crate::native::session) fn apply(
    local: &LocalHost,
    preferences: &InputPreferences,
) -> Result<Option<InputFrame>, Reason> {
    apply_host(&local.host, preferences, |revision| {
        local.set_deep_preferences_revision(revision)
    })
}

pub(in crate::native::session) fn apply_host(
    host: &Host,
    preferences: &InputPreferences,
    before_apply: impl FnOnce(u64),
) -> Result<Option<InputFrame>, Reason> {
    let mut actual = host.engine.borrow_mut();
    let mut projected = host.projection.borrow_mut();
    if host.quarantined.get() || !actual.idle_for_preferences() || !projected.idle_for_preferences()
    {
        return Ok(None);
    }
    let before = actual.frame();
    let mut projection = projected.frame();
    projection.revision = before.revision;
    if before != projection
        || actual.search_snapshot_version() != projected.search_snapshot_version()
    {
        return Err(Reason::IncompatibleHost);
    }
    let config = preferences.input_config();
    let scheme = preferences.scheme_config();
    let actual_update = actual
        .prepare_idle_preferences_with_punctuation(
            config,
            scheme.clone(),
            preferences.mixed_input,
            preferences.punctuation_mode(),
        )
        .map_err(|_| Reason::IncompatibleHost)?;
    let projected_update = projected
        .prepare_idle_preferences_with_punctuation(
            config,
            scheme,
            preferences.mixed_input,
            preferences.punctuation_mode(),
        )
        .map_err(|_| Reason::IncompatibleHost)?;
    before_apply(preferences.revision);
    actual_update.apply();
    projected_update.apply();
    Ok(Some(actual.frame()))
}

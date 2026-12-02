use super::{SchemeAdmission, WordKey, WordTrace};
use crate::{
    Config, Lexicon, TransitionCache, TransitionCacheStatistics, TransitionPhysicalStatistics,
};
use cloudleaf_pinyin::SchemeConfig;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

const SESSIONS: usize = 8;
const INPUT_BYTES: usize = 64;
const MAX_SYLLABLE_BYTES: usize = 6;
const PROPOSALS: usize = 2048;
const PROPOSALS_PER_START: usize = 256;
static OPEN_SESSIONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntersectionMode {
    Transitions,
    Incremental,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IntersectionCacheStatistics {
    pub transitions: TransitionCacheStatistics,
    pub physical: TransitionPhysicalStatistics,
    pub replayed_starts: u64,
    pub replayed_work: u64,
    pub replayed_proposals: u64,
    pub retained_bytes: usize,
}

type Proposal = (WordKey, WordTrace);

#[derive(Clone, Copy)]
pub(super) struct StartTrace {
    pub start: usize,
    pub end: usize,
    pub work: usize,
    last_visited: usize,
}

struct Trace {
    rows: Vec<Proposal>,
    starts: [Option<StartTrace>; INPUT_BYTES],
}

impl Trace {
    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            starts: [None; INPUT_BYTES],
        }
    }

    fn clear(&mut self) {
        self.rows.clear();
        self.starts.fill(None);
    }
}

/// 每实例只缓存上次组合的词条提议。词典、输入生命周期和资源代次由会话所有者管理。
pub struct IntersectionCache {
    pub(super) transitions: TransitionCache,
    identity: Option<Arc<()>>,
    mode: IntersectionMode,
    previous: Trace,
    current: Trace,
    raw: String,
    previous_scheme: Option<SchemeConfig>,
    previous_limits: (usize, usize, usize),
    stable_before: usize,
    capture_before: usize,
    replay_counts: (u64, u64, u64),
}

impl IntersectionCache {
    pub fn try_new(mode: IntersectionMode) -> Option<Self> {
        OPEN_SESSIONS
            .fetch_update(Relaxed, Relaxed, |active| {
                (active < SESSIONS).then_some(active + 1)
            })
            .ok()?;
        Some(Self {
            transitions: TransitionCache::default(),
            identity: None,
            mode,
            previous: Trace::empty(),
            current: Trace::empty(),
            raw: String::new(),
            previous_scheme: None,
            previous_limits: (0, 0, 0),
            stable_before: 0,
            capture_before: 0,
            replay_counts: (0, 0, 0),
        })
    }

    pub fn mode(&self) -> IntersectionMode {
        self.mode
    }

    pub fn statistics(&self) -> IntersectionCacheStatistics {
        IntersectionCacheStatistics {
            transitions: self.transitions.statistics(),
            physical: self.transitions.physical_statistics(),
            replayed_starts: self.replay_counts.0,
            replayed_work: self.replay_counts.1,
            replayed_proposals: self.replay_counts.2,
            retained_bytes: Self::metadata_bytes()
                + self.transitions.estimated_bytes()
                + self.raw.capacity()
                + (self.previous.rows.capacity() + self.current.rows.capacity())
                    * std::mem::size_of::<Proposal>(),
        }
    }

    pub fn capacity_bytes() -> usize {
        Self::metadata_bytes()
            + TransitionCache::capacity_bytes()
            + INPUT_BYTES
            + 2 * PROPOSALS * std::mem::size_of::<Proposal>()
    }

    fn metadata_bytes() -> usize {
        std::mem::size_of::<Self>() - std::mem::size_of::<TransitionCache>()
    }

    pub fn clear(&mut self) {
        self.identity = None;
        self.transitions.release();
        self.previous = Trace::empty();
        self.current = Trace::empty();
        self.raw = String::new();
        self.previous_scheme = None;
        self.stable_before = 0;
        self.capture_before = 0;
    }

    pub(super) fn begin(
        &mut self,
        lexicon: &Lexicon,
        raw: &str,
        config: &Config,
        scheme: &SchemeConfig,
        admission: SchemeAdmission,
    ) {
        if self
            .identity
            .as_ref()
            .is_some_and(|id| !Arc::ptr_eq(id, &lexicon.identity))
        {
            self.clear();
        }
        self.identity = Some(lexicon.identity.clone());
        self.transitions.bind(lexicon);
        self.current.clear();
        self.stable_before = 0;
        self.capture_before = 0;
        if self.mode != IntersectionMode::Incremental
            || admission != SchemeAdmission::ReachableSuffix
            || !scheme.fuzzy.is_empty()
            || scheme.correction.is_some()
            || raw.len() > INPUT_BYTES
            || !raw.bytes().all(|b| b.is_ascii_lowercase())
        {
            self.raw.clear();
            self.previous.clear();
            return;
        }
        let limits = (
            config.max_expansions,
            config.max_resident_paths,
            config.max_edges,
        );
        let common = self.raw.len().min(raw.len());
        if self.previous_limits == limits
            && self.previous_scheme.as_ref() == Some(scheme)
            && raw.len().abs_diff(self.raw.len()) == 1
            && raw.as_bytes()[..common] == self.raw.as_bytes()[..common]
        {
            // 保留弧的终点严格早于新旧共同末尾，旧终态不会在新图里变成中间状态。
            self.stable_before = common.saturating_sub(MAX_SYLLABLE_BYTES);
        }
        self.previous_limits = limits;
        self.previous_scheme = Some(scheme.clone());
        self.raw = raw.into();
        self.capture_before = raw.len().saturating_sub(MAX_SYLLABLE_BYTES);
    }

    pub(super) fn replay(&self, start: usize, remaining: usize) -> Option<StartTrace> {
        if start >= self.stable_before {
            return None;
        }
        self.previous.starts[start]
            .filter(|row| row.last_visited < self.stable_before && row.work <= remaining)
    }

    pub(super) fn proposal(&self, index: usize) -> Proposal {
        self.previous.rows[index]
    }

    pub(super) fn reuse(&mut self, start: usize, trace: StartTrace) {
        self.replay_counts.0 = self.replay_counts.0.saturating_add(1);
        self.replay_counts.1 = self.replay_counts.1.saturating_add(trace.work as u64);
        self.replay_counts.2 = self
            .replay_counts
            .2
            .saturating_add((trace.end - trace.start) as u64);
        let (_, slot) = self.record_start(start);
        let count = trace.end - trace.start;
        if slot && self.current.rows.len() + count <= PROPOSALS {
            let offset = self.current.rows.len();
            self.current
                .rows
                .extend_from_slice(&self.previous.rows[trace.start..trace.end]);
            self.finish_start(start, offset, trace.last_visited, trace.work, true);
        }
    }

    pub(super) fn record_start(&mut self, start: usize) -> (usize, bool) {
        let len = self.current.rows.len();
        let retain = start < self.capture_before && len < PROPOSALS;
        if retain && self.current.rows.capacity() == 0 {
            self.current.rows.reserve_exact(PROPOSALS);
        }
        (len, retain)
    }

    pub(super) fn record(
        &mut self,
        offset: usize,
        keep: &mut bool,
        key: WordKey,
        trace: WordTrace,
    ) {
        if !*keep {
            return;
        }
        if self.current.rows.len() == PROPOSALS
            || self.current.rows.len() - offset == PROPOSALS_PER_START
        {
            self.current.rows.truncate(offset);
            *keep = false;
        } else {
            self.current.rows.push((key, trace));
        }
    }

    pub(super) fn finish_start(
        &mut self,
        start: usize,
        offset: usize,
        last_visited: usize,
        work: usize,
        keep: bool,
    ) {
        if keep && last_visited < self.capture_before {
            self.current.starts[start] = Some(StartTrace {
                start: offset,
                end: self.current.rows.len(),
                work,
                last_visited,
            });
        } else if keep {
            self.current.rows.truncate(offset);
        }
    }

    pub(super) fn finish(&mut self, complete: bool) {
        // 未完整遍历的当前起点没有覆盖证明，整轮可重放缓存都舍弃。
        if complete && self.capture_before != 0 {
            std::mem::swap(&mut self.current, &mut self.previous);
        } else {
            self.previous.clear();
        }
        self.current.clear();
    }
}

impl Drop for IntersectionCache {
    fn drop(&mut self) {
        OPEN_SESSIONS.fetch_sub(1, Relaxed);
    }
}

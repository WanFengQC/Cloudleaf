use crate::{
    CoreError, PhoneticHypotheses, PinyinScheme, SchemeConfig, interpret, legal_syllables,
};
use std::mem::size_of;

pub const MAX_PREFIX_CACHE_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PrefixCacheStatistics {
    pub hits: usize,
    pub reused_arcs: usize,
    pub retained_bytes: usize,
}

/// 调用者按会话和资源代次拥有这份单条解释缓存。
#[derive(Default)]
pub struct PrefixInterpretationCache {
    previous: Option<(SchemeConfig, PhoneticHypotheses)>,
    statistics: PrefixCacheStatistics,
}

impl PrefixInterpretationCache {
    pub fn clear(&mut self) {
        self.previous = None;
        self.statistics.retained_bytes = 0;
    }

    pub fn statistics(&self) -> PrefixCacheStatistics {
        self.statistics
    }

    pub fn interpret(
        &mut self,
        raw: &str,
        config: &SchemeConfig,
    ) -> Result<PhoneticHypotheses, CoreError> {
        let previous = self.previous.take();
        self.statistics.retained_bytes = 0;
        if raw.is_empty()
            || raw.len() > config.limits.max_input_bytes
            || !raw.bytes().all(|byte| byte.is_ascii_lowercase())
            || !matches!(
                config.scheme,
                PinyinScheme::FullPinyin | PinyinScheme::AbbreviatedPinyin
            )
            || !config.fuzzy.is_empty()
            || config.correction.is_some()
        {
            return interpret(raw, config);
        }
        let resumed = previous
            .and_then(|(old_config, old)| (old_config == *config).then_some(old))
            .and_then(|old| resume(old, raw, config));
        let result = if let Some((result, retained)) = resumed {
            self.statistics.hits += 1;
            self.statistics.reused_arcs += retained;
            result
        } else {
            interpret(raw, config)?
        };
        if result.budget.is_none() && !result.waiting {
            let bytes = size_of::<Self>()
                + result.raw.len()
                + result.keys.len()
                + size_of::<usize>() * result.raw_offsets.len()
                + size_of::<crate::PhoneticArc>() * result.arcs.len()
                + result
                    .arcs
                    .iter()
                    .map(|arc| arc.syllable.len())
                    .sum::<usize>();
            // 支持的配置不含模糊或纠错，弧的变更列表为空。记录克隆保留的有效容器字节。
            if bytes <= MAX_PREFIX_CACHE_BYTES {
                self.previous = Some((config.clone(), result.clone()));
                self.statistics.retained_bytes = bytes;
            }
        }
        Ok(result)
    }
}

fn resume(
    old: PhoneticHypotheses,
    raw: &str,
    config: &SchemeConfig,
) -> Option<(PhoneticHypotheses, usize)> {
    let common = old.raw.len().min(raw.len());
    if old.raw.len().abs_diff(raw.len()) != 1
        || old.raw.as_bytes()[..common] != raw.as_bytes()[..common]
    {
        return None;
    }
    let from = common.saturating_sub(crate::MAX_SYLLABLE_LEN - 1);
    if from == 0 {
        return None;
    }
    let mut tail = interpret(&raw[from..], config).ok()?;
    let mut reused = old.arcs;
    let count = reused.partition_point(|arc| arc.start < from);
    let passes = if config.scheme == PinyinScheme::AbbreviatedPinyin {
        2
    } else {
        1
    };
    // 拆分会改变原解析的弧与工作停止顺序，触及总上限时必须重新完整解析。
    tail.work += from * legal_syllables().len() * passes;
    if count == 0
        || tail.budget.is_some()
        || tail.work >= config.limits.max_work
        || count + tail.arcs.len() >= config.limits.max_arcs
    {
        return None;
    }
    reused.truncate(count);
    for arc in &mut tail.arcs {
        arc.start += from;
        arc.end += from;
        arc.raw_start += from;
        arc.raw_end += from;
    }
    reused.append(&mut tail.arcs);
    tail.arcs = reused;
    tail.raw = raw.into();
    tail.keys = raw.into();
    tail.raw_offsets = (0..=raw.len()).collect();
    Some((tail, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_and_full_interpretations_match_with_ambiguous_edits_and_limits() {
        let mut config = SchemeConfig::default();
        for scheme in [PinyinScheme::FullPinyin, PinyinScheme::AbbreviatedPinyin] {
            config.scheme = scheme;
            let tokens = ["sha", "xing", "an", "zhang", "he", "nan", "shuang", "hao"];
            let mut seed = 92431u32;
            let mut cache = PrefixInterpretationCache::default();
            for _ in 0..80 {
                let mut text = String::new();
                for _ in 0..5 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    text.push_str(tokens[(seed >> 15) as usize % tokens.len()]);
                }
                let prefix = &text[..text.len() - 1];
                for raw in [prefix, text.as_str(), prefix] {
                    assert_eq!(cache.interpret(raw, &config), interpret(raw, &config));
                    assert!(cache.statistics().retained_bytes <= MAX_PREFIX_CACHE_BYTES);
                }
            }
            assert!(cache.statistics().hits > 100);
        }
        config.limits.max_arcs = 225;
        for limit in [7_100, 200_000] {
            config.limits.max_work = limit;
            let mut cache = PrefixInterpretationCache::default();
            for raw in ["nnnnnnnn", "nnnnnnnnn", "nnnnnnnn", "nnnn'nnnn", ""] {
                assert_eq!(cache.interpret(raw, &config), interpret(raw, &config));
            }
            assert_eq!(cache.statistics().retained_bytes, 0);
        }
    }
}

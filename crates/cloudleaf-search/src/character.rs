use crate::Lexicon;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const BOS: u32 = 0x110000;
const EOS: u32 = 0x110001;
const UNK: u32 = 0x110002;

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) key: u64,
    count: u64,
    pub(crate) units: i64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct EntryScore {
    pub first: u32,
    pub last: u32,
    pub internal: i64,
    pub characters: usize,
    pub unknown: usize,
}

/// 数字键与词条内部转移只在模型载入时生成；输入查询不分配临时token或计算对数。
#[derive(Clone, Debug)]
pub(crate) struct CharacterModel {
    pub(crate) lexicon_identity: std::sync::Arc<()>,
    rows: Vec<Row>,
    vocabulary: Vec<u32>,
    denominators: Vec<i64>,
    starts: Vec<usize>,
    unigram: Vec<i64>,
    entries: Vec<EntryScore>,
}

fn key(previous: u32, next: u32) -> u64 {
    (u64::from(previous) << 32) | u64::from(next)
}

fn token(text: &str) -> u32 {
    match text {
        "<bos>" => BOS,
        "<eos>" => EOS,
        "<unk>" => UNK,
        _ => text.chars().next().unwrap() as u32,
    }
}

fn text(token: u32) -> String {
    match token {
        BOS => "<bos>".into(),
        EOS => "<eos>".into(),
        UNK => "<unk>".into(),
        _ => char::from_u32(token).unwrap().to_string(),
    }
}

impl CharacterModel {
    pub(crate) fn from_counts(
        vocabulary: &BTreeSet<String>,
        pairs: &BTreeMap<(String, String), u64>,
        totals: &BTreeMap<String, u64>,
        incoming: &BTreeMap<String, u64>,
        lexicon: &Lexicon,
        witten_bell: bool,
    ) -> Self {
        let mut vocabulary: Vec<_> = vocabulary.iter().map(|value| token(value)).collect();
        vocabulary.sort_unstable();
        let size = vocabulary.len() as u64;
        let mapped = |value: &str| {
            if value == "<bos>" {
                vocabulary.len()
            } else {
                vocabulary.binary_search(&token(value)).unwrap()
            }
        };
        let mut types = BTreeMap::<&str, u64>::new();
        for (previous, _) in pairs.keys() {
            *types.entry(previous).or_default() += 1;
        }
        let total = incoming.values().sum::<u64>() + size;
        let unigram = if witten_bell {
            vocabulary
                .iter()
                .map(|value| {
                    crate::model::log2_fixed(incoming.get(&text(*value)).copied().unwrap_or(0) + 1)
                })
                .collect()
        } else {
            Vec::new()
        };
        let denominators: Vec<_> = vocabulary
            .iter()
            .copied()
            .chain(std::iter::once(BOS))
            .map(|value| {
                let name = text(value);
                let count = totals.get(&name).copied().unwrap_or(0);
                if witten_bell {
                    let observed = types.get(name.as_str()).copied().unwrap_or(1);
                    crate::model::log2_fixed((count + observed) * total)
                        - crate::model::log2_fixed(observed)
                } else {
                    crate::model::log2_fixed(count + size)
                }
            })
            .collect();
        let mut rows: Vec<_> = pairs
            .iter()
            .map(|((previous, next), count)| {
                let previous_index = mapped(previous);
                let units = if witten_bell {
                    let observed = types[previous.as_str()];
                    let denominator = (totals[previous] + observed) * total;
                    let numerator = count * total + observed * (incoming[next] + 1);
                    crate::model::log2_fixed(numerator) - crate::model::log2_fixed(denominator)
                } else {
                    crate::model::log2_fixed(count + 1) - denominators[previous_index]
                };
                Row {
                    key: key(previous_index as u32, mapped(next) as u32),
                    count: *count,
                    units,
                }
            })
            .collect();
        rows.sort_unstable_by_key(|row| row.key);
        let starts = (0..=vocabulary.len() + 1)
            .map(|index| rows.partition_point(|row| (row.key >> 32) < index as u64))
            .collect();
        let mut model = Self {
            lexicon_identity: lexicon.identity.clone(),
            rows,
            vocabulary,
            denominators,
            starts,
            unigram,
            entries: Vec::with_capacity(lexicon.entries().len()),
        };
        model.compile_entries(lexicon);
        model
    }

    /// 新词层仅重编译词条字符缓存；原观测、概率和未知字符映射保持不变。
    pub(crate) fn rebound(&self, lexicon: &Lexicon) -> Self {
        let mut model = self.clone();
        model.lexicon_identity = lexicon.identity.clone();
        model.entries = Vec::with_capacity(lexicon.entries().len());
        model.compile_entries(lexicon);
        model
    }

    fn compile_entries(&mut self, lexicon: &Lexicon) {
        for entry in lexicon.entries() {
            let mut characters = entry.text.chars();
            let first = self.known(characters.next().unwrap());
            let mut score = EntryScore {
                first,
                last: first,
                internal: 0,
                characters: 1,
                unknown: usize::from(first as usize == self.vocabulary.len() - 1),
            };
            for character in characters {
                let next = self.known(character);
                score.internal += self.transition(score.last, next);
                score.last = next;
                score.characters += 1;
                score.unknown += usize::from(next as usize == self.vocabulary.len() - 1);
            }
            self.entries.push(score);
        }
    }

    pub(crate) fn transition_row(&self, previous: u32) -> &[Row] {
        let index = if previous == BOS {
            self.vocabulary.len()
        } else {
            previous as usize
        };
        &self.rows[self.starts[index]..self.starts[index + 1]]
    }
    pub(crate) fn unobserved_bias(&self, previous: u32) -> i64 {
        let index = if previous == BOS {
            self.vocabulary.len()
        } else {
            previous as usize
        };
        -self.denominators[index]
    }
    pub(crate) fn unobserved_next(&self, next: u32) -> i64 {
        if self.unigram.is_empty() {
            0
        } else {
            self.unigram[next as usize]
        }
    }

    pub(crate) fn known(&self, value: char) -> u32 {
        let value = value as u32;
        self.vocabulary
            .binary_search(&value)
            .unwrap_or(self.vocabulary.len() - 1) as u32
    }

    pub(crate) fn entry(&self, index: usize) -> EntryScore {
        self.entries[index]
    }

    pub(crate) fn transition(&self, previous: u32, next: u32) -> i64 {
        let previous = if previous == BOS {
            self.vocabulary.len()
        } else {
            previous as usize
        };
        let rows = &self.rows[self.starts[previous]..self.starts[previous + 1]];
        if let Ok(index) = rows.binary_search_by_key(&next, |row| row.key as u32) {
            rows[index].units
        } else {
            -self.denominators[previous]
                + if self.unigram.is_empty() {
                    0
                } else {
                    self.unigram[next as usize]
                }
        }
    }

    pub(crate) fn direct_support(&self, text: &str) -> Option<(usize, usize, i64)> {
        let mut length = 0;
        let mut observed = 0;
        let mut score = 0;
        let mut previous = BOS;
        let eos = (self.vocabulary.len() - 2) as u32;
        let unknown = eos + 1;
        for next in text.chars().map(|value| self.known(value)).chain([eos]) {
            let rows = self.transition_row(previous);
            if let Ok(index) = rows.binary_search_by_key(&next, |row| row.key as u32) {
                let row = &rows[index];
                observed += usize::from(row.count != 0 && previous != unknown && next != unknown);
                score += row.units;
            } else {
                score += self.unobserved_bias(previous) + self.unobserved_next(next);
            }
            previous = next;
            length += usize::from(next != eos);
        }
        (length != 0).then_some((length, observed, score))
    }

    pub(crate) fn finish(&self, previous: u32) -> i64 {
        self.transition(previous, (self.vocabulary.len() - 2) as u32)
    }

    pub(crate) fn write_tsv(&self, output: &mut String) {
        for row in &self.rows {
            let previous = (row.key >> 32) as usize;
            let previous = if previous == self.vocabulary.len() {
                BOS
            } else {
                self.vocabulary[previous]
            };
            output.push_str(&format!(
                "{}\t{}\t{}\n",
                text(previous),
                text(self.vocabulary[row.key as u32 as usize]),
                row.count
            ));
        }
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.rows.capacity() * std::mem::size_of::<Row>()
            + self.vocabulary.capacity() * std::mem::size_of::<u32>()
            + self.denominators.capacity() * std::mem::size_of::<i64>()
            + self.starts.capacity() * std::mem::size_of::<usize>()
            + self.unigram.capacity() * std::mem::size_of::<i64>()
            + self.entries.capacity() * std::mem::size_of::<EntryScore>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolated_rows_and_unseen_history_normalize_with_fixed_point_rounding() {
        let lexicon = Lexicon::from_tsv("# cloudleaf-dictionary-v1\nid\tpinyin\ttext\tfrequency\tannotation\tsource\na\tma\t甲\t0\t\tmechanical\n").unwrap();
        let vocabulary = BTreeSet::from(["甲".into(), "乙".into(), "<eos>".into(), "<unk>".into()]);
        let pairs = BTreeMap::from([
            (("<bos>".into(), "甲".into()), 4),
            (("<bos>".into(), "乙".into()), 2),
            (("甲".into(), "乙".into()), 3),
            (("甲".into(), "<eos>".into()), 1),
            (("乙".into(), "<eos>".into()), 5),
        ]);
        let totals = BTreeMap::from([("<bos>".into(), 6), ("甲".into(), 4), ("乙".into(), 5)]);
        let incoming = BTreeMap::from([("甲".into(), 4), ("乙".into(), 5), ("<eos>".into(), 6)]);
        let model =
            CharacterModel::from_counts(&vocabulary, &pairs, &totals, &incoming, &lexicon, true);
        for previous in (0..model.vocabulary.len() as u32).chain(std::iter::once(BOS)) {
            let sum: f64 = (0..model.vocabulary.len() as u32)
                .map(|next| 2_f64.powf(model.transition(previous, next) as f64 / 1024.0))
                .sum();
            assert!((sum - 1.0).abs() < 0.003, "{previous}: {sum}");
        }
    }
}

#[cfg(test)]
mod rebound_tests {
    use super::BOS;
    use crate::{LanguageModelSnapshot, Lexicon};
    use std::sync::Arc;

    #[test]
    fn user_entries_recompile_character_cache_without_rebinding_old_indices() {
        let header = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n";
        let base = format!(
            "{header}a\tni\t你\t\tunknown\t\tmechanical\ta\tMIT\nb\thao\t好\t\tunknown\t\tmechanical\tb\tMIT\n"
        );
        let combined =
            format!("{base}user:1\tni hao\t你好\t\tunknown\t\tuser\tuser:1\tuser-private\n");
        let lexicon = Lexicon::from_tsv(&base).unwrap();
        let target = Lexicon::from_tsv(&combined).unwrap();
        let sha = "7".repeat(64);
        for kind in ["character_bigram", "character_bigram_witten_bell"] {
            let metadata = format!(
                "# cloudleaf-language-v1\nlexicon_sha256\t{sha}\nsource_sha256\t{sha}\nsource_id\tcloudleaf:mechanical-rebound\nlicense_id\tMIT\ntokenization\tunicode-scalar-v1\nusage\tmechanical\nkind\t{kind}\ntraining_split\ttrain\nprevious\tnext\tcount\n"
            );
            let model = LanguageModelSnapshot::train(
                &metadata,
                &lexicon,
                &sha,
                &[
                    vec!["你".into(), "好".into()],
                    vec!["你".into(), "你".into()],
                ],
            )
            .unwrap();
            let original = model.model().character.as_ref().unwrap();
            let rebound = original.rebound(&target);
            assert_eq!(original.entries.len(), 2);
            assert_eq!(rebound.entries.len(), 3);
            assert!(Arc::ptr_eq(&rebound.lexicon_identity, &target.identity));
            assert!(!Arc::ptr_eq(
                &rebound.lexicon_identity,
                &original.lexicon_identity
            ));
            for previous in std::iter::once(BOS).chain(0..original.vocabulary.len() as u32) {
                for next in 0..original.vocabulary.len() as u32 {
                    assert_eq!(
                        original.transition(previous, next),
                        rebound.transition(previous, next)
                    );
                }
            }
            let a = original.entry(0);
            let b = original.entry(1);
            let added = rebound.entry(2);
            assert_eq!(
                (added.first, added.last, added.characters),
                (a.first, b.last, 2)
            );
            assert_eq!(added.internal, original.transition(a.last, b.first));
            assert_eq!(added.unknown, a.unknown + b.unknown);
            assert_eq!(rebound.entry(0).internal, original.entry(0).internal);
        }
    }
}

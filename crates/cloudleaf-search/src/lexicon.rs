use crate::{ErrorKind, SearchError};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrequencyKind {
    Unknown,
    Manual,
    Count,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub id: String,
    pub pinyin: String,
    pub text: String,
    pub frequency: Option<u32>,
    pub frequency_kind: FrequencyKind,
    pub annotation: String,
    pub source: String,
    pub source_record_id: String,
    pub license_id: String,
    pub(crate) letters: Vec<u8>,
    pub(crate) boundaries: SyllableBoundaries,
}

// 词典已验证拼音最多 80 字节，Trie 相交只沿这批词条的规范拼音遍历。
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct SyllableBoundaries(u128);

impl SyllableBoundaries {
    pub(crate) fn insert(&mut self, offset: usize) {
        self.0 |= 1 << offset;
    }

    pub(crate) fn contains(self, offset: usize) -> bool {
        self.0 & (1 << offset) != 0
    }

    pub(crate) fn last_or_start(self) -> usize {
        127usize.saturating_sub(self.0.leading_zeros() as usize)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TrieNode {
    pub next: BTreeMap<u8, usize>,
    pub exact: Vec<usize>,
    pub prefix: Vec<usize>,
}

const NO_SYLLABLE: u16 = u16::MAX;

#[derive(Clone)]
struct SyllableLetter {
    children: [u16; 26],
    id: u16,
}

impl Default for SyllableLetter {
    fn default() -> Self {
        Self {
            children: [NO_SYLLABLE; 26],
            id: NO_SYLLABLE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SyllableJump {
    id: u16,
    target: u32,
}

/// 跳表的目标是现有字母 Trie 节点，同一规范读音保留原来的边界检查与词条顺序。
#[derive(Debug)]
struct AbbreviationIndex {
    offsets: Vec<u32>,
    jumps: Vec<SyllableJump>,
}

impl AbbreviationIndex {
    fn build(trie: &crate::layer::Trie, bytes: usize) -> Option<Self> {
        let overhead = std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>();
        let lengths = trie.len() + 1;
        let free = bytes.checked_sub(overhead + lengths * std::mem::size_of::<u32>())?;
        let labels = cloudleaf_pinyin::legal_syllables();
        // 合法音节总长度给出静态 Trie 上界，预留的临时空间也受同一可用额度约束。
        let alphabet_capacity = 1 + labels.iter().map(|label| label.len()).sum::<usize>();
        let free = free.checked_sub(alphabet_capacity * std::mem::size_of::<SyllableLetter>())?;
        let max_jumps = free / std::mem::size_of::<SyllableJump>();
        let mut alphabet = Vec::new();
        alphabet.try_reserve_exact(alphabet_capacity).ok()?;
        alphabet.push(SyllableLetter::default());
        for (id, label) in labels.iter().enumerate() {
            let mut parent = 0;
            for byte in label.bytes() {
                let slot = usize::from(byte - b'a');
                let mut child = alphabet[parent].children[slot];
                if child == NO_SYLLABLE {
                    child = u16::try_from(alphabet.len()).expect("规范音节表长度有限");
                    alphabet.push(SyllableLetter::default());
                    alphabet[parent].children[slot] = child;
                }
                parent = usize::from(child);
            }
            alphabet[parent].id = u16::try_from(id).expect("规范音节表长度有限");
        }

        let mut offsets = Vec::new();
        offsets.try_reserve_exact(lengths).ok()?;
        let mut count = 0;
        for start in 0..trie.len() {
            offsets.push(u32::try_from(count).ok()?);
            Self::walk(trie, start, &alphabet, 0, &mut |_| count += 1);
            if count > max_jumps {
                return None;
            }
        }
        offsets.push(u32::try_from(count).ok()?);
        let mut jumps = Vec::new();
        jumps.try_reserve_exact(count).ok()?;
        for start in 0..trie.len() {
            Self::walk(trie, start, &alphabet, 0, &mut |jump| jumps.push(jump));
        }
        Some(Self { offsets, jumps })
    }

    fn walk(
        trie: &crate::layer::Trie,
        node: usize,
        alphabet: &[SyllableLetter],
        state: usize,
        visit: &mut impl FnMut(SyllableJump),
    ) {
        for (&byte, &target) in &trie[node].next {
            let label = alphabet[state].children[usize::from(byte - b'a')];
            if label == NO_SYLLABLE {
                continue;
            }
            let id = alphabet[usize::from(label)].id;
            if id != NO_SYLLABLE {
                visit(SyllableJump {
                    id,
                    target: u32::try_from(target).expect("词典节点预算小于 u32 上限"),
                });
            }
            Self::walk(trie, target, alphabet, usize::from(label), visit);
        }
    }

    fn follow(&self, node: usize, id: u16) -> Option<Option<usize>> {
        let bounds = self.offsets.get(node..=node + 1)?;
        let row = &self.jumps[bounds[0] as usize..bounds[1] as usize];
        Some(
            row.binary_search_by_key(&id, |jump| jump.id)
                .ok()
                .map(|index| row[index].target as usize),
        )
    }

    fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + self.offsets.capacity() * std::mem::size_of::<u32>()
            + self.jumps.capacity() * std::mem::size_of::<SyllableJump>()
    }
}

/// 只读词条与读音索引，装载后可在多个查询之间复用。
#[derive(Clone, Debug)]
pub struct Lexicon {
    pub(crate) entries: crate::layer::Entries,
    pub(crate) trie: crate::layer::Trie,
    pub(crate) identity: Arc<()>,
    abbreviation_index: Option<Arc<AbbreviationIndex>>,
    pub(crate) preferences: Option<Vec<u32>>,
    pub(crate) base_memory: Option<LexiconMemory>,
}

/// 固定Rust1.90容器布局的保守预估，不是RSS或allocator硬上界。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LexiconMemory {
    pub owned_capacity_bytes: usize,
    pub btree_node_estimate_bytes: usize,
    pub total_estimated_bytes: usize,
}

/// 载入预算由宿主设定；v2默认容量不继承旧原型十万条上限。
#[derive(Clone, Debug)]
pub struct LoadLimits {
    pub max_bytes: usize,
    pub max_entries: usize,
    pub max_trie_nodes: usize,
}

impl Default for LoadLimits {
    fn default() -> Self {
        Self {
            max_bytes: 128 * 1024 * 1024,
            max_entries: 1_000_000,
            max_trie_nodes: 4_000_000,
        }
    }
}

fn clean(value: &str, max: usize, empty: bool) -> bool {
    (empty || !value.is_empty())
        && value.chars().count() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

impl Lexicon {
    pub fn from_tsv(text: &str) -> Result<Self, SearchError> {
        Self::from_tsv_with_limits(text, &LoadLimits::default())
    }

    pub fn from_tsv_with_limits(text: &str, limits: &LoadLimits) -> Result<Self, SearchError> {
        let invalid = || SearchError::new(ErrorKind::InvalidLexicon, "词典格式或字段无效");
        if !(1..=512 * 1024 * 1024).contains(&limits.max_bytes)
            || !(1..=5_000_000).contains(&limits.max_entries)
            || !(1..=20_000_000).contains(&limits.max_trie_nodes)
        {
            return Err(SearchError::new(
                ErrorKind::InvalidConfig,
                "词典装载预算无效",
            ));
        }
        if text.len() > limits.max_bytes || text.starts_with('\u{feff}') {
            return Err(invalid());
        }
        let mut lines = text.lines();
        let v2 = match lines.next() {
            Some("# cloudleaf-lexicon-v2") => true,
            Some("# cloudleaf-dictionary-v1") => false,
            _ => return Err(invalid()),
        };
        if v2 && text.contains('\r') {
            return Err(invalid());
        }
        let expected = if v2 {
            "id\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id"
        } else {
            "id\tpinyin\ttext\tfrequency\tannotation\tsource"
        };
        if lines.next() != Some(expected) {
            return Err(invalid());
        }
        if !v2 && text.len() > 16 * 1024 * 1024 {
            return Err(invalid());
        }
        let mut entries = Vec::new();
        let mut ids = BTreeSet::new();
        for (index, line) in lines.enumerate() {
            let result = (|| {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() != if v2 { 9 } else { 6 }
                    || entries.len() >= limits.max_entries
                    || (!v2 && entries.len() >= 100_000)
                {
                    return Err(invalid());
                }
                let id = fields[0];
                let pinyin = fields[1];
                let words: Vec<_> = pinyin.split(' ').collect();
                if !identifier(id)
                    || !ids.insert(id.to_owned())
                    || !clean(fields[2], 64, false)
                    || words.len() > 16
                    || pinyin.len() > 80
                    || words.iter().any(|w| {
                        !w.bytes().all(|b| b.is_ascii_lowercase())
                            || !cloudleaf_pinyin::is_syllable(w)
                    })
                {
                    return Err(invalid());
                }
                let kind = if v2 {
                    match fields[4] {
                        "unknown" => FrequencyKind::Unknown,
                        "manual" => FrequencyKind::Manual,
                        "count" => FrequencyKind::Count,
                        _ => return Err(invalid()),
                    }
                } else {
                    FrequencyKind::Manual
                };
                let frequency = if kind == FrequencyKind::Unknown {
                    if !fields[3].is_empty() {
                        return Err(invalid());
                    }
                    None
                } else {
                    if fields[3].is_empty() || !fields[3].bytes().all(|b| b.is_ascii_digit()) {
                        return Err(invalid());
                    }
                    Some(fields[3].parse().map_err(|_| invalid())?)
                };
                let (annotation, source, source_record_id, license_id) = if v2 {
                    (fields[5], fields[6], fields[7], fields[8])
                } else {
                    (fields[4], fields[5], id, "MIT")
                };
                if !clean(annotation, 256, true)
                    || !identifier(source)
                    || !identifier(source_record_id)
                    || !identifier(license_id)
                {
                    return Err(invalid());
                }
                let mut letters = Vec::new();
                let mut boundaries = SyllableBoundaries::default();
                for word in words {
                    if !letters.is_empty() {
                        boundaries.insert(letters.len());
                    }
                    letters.extend_from_slice(word.as_bytes());
                }
                Ok(Entry {
                    id: id.into(),
                    pinyin: pinyin.into(),
                    text: fields[2].into(),
                    frequency,
                    frequency_kind: kind,
                    annotation: annotation.into(),
                    source: source.into(),
                    source_record_id: source_record_id.into(),
                    license_id: license_id.into(),
                    letters,
                    boundaries,
                })
            })();
            entries.push(result.map_err(|e: SearchError| e.at_line(index + 3))?);
        }
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        let mut trie = vec![TrieNode::default()];
        for (entry_index, entry) in entries.iter().enumerate() {
            let last_start = entry.boundaries.last_or_start();
            let mut node = 0;
            for (offset, byte) in entry.letters.iter().enumerate() {
                node = if let Some(next) = trie[node].next.get(byte) {
                    *next
                } else {
                    let next = trie.len();
                    if next >= limits.max_trie_nodes {
                        return Err(SearchError::new(
                            ErrorKind::InvalidLexicon,
                            "词典读音索引超出装载预算",
                        ));
                    }
                    trie.push(TrieNode::default());
                    trie[node].next.insert(*byte, next);
                    next
                };
                let consumed = offset + 1;
                if consumed > last_start && consumed < entry.letters.len() {
                    trie[node].prefix.push(entry_index);
                }
            }
            trie[node].exact.push(entry_index);
        }
        entries.shrink_to_fit();
        trie.shrink_to_fit();
        for entry in &mut entries {
            entry.letters.shrink_to_fit();
        }
        for node in &mut trie {
            node.exact.shrink_to_fit();
            node.prefix.shrink_to_fit();
        }
        Ok(Self {
            entries: crate::layer::Entries::new(entries),
            trie: crate::layer::Trie::new(trie),
            identity: Arc::new(()),
            abbreviation_index: None,
            preferences: None,
            base_memory: None,
        })
    }

    /// 由宿主在发布快照前准备。超出已有索引预算或分配失败时使用字母 Trie。
    pub fn prepare_abbreviation_index(&mut self, max_estimated_bytes: usize) {
        if self.base_memory.is_none()
            && self.abbreviation_index.is_none()
            && let Some(available) =
                max_estimated_bytes.checked_sub(self.memory_estimate().total_estimated_bytes)
        {
            self.abbreviation_index = AbbreviationIndex::build(&self.trie, available).map(Arc::new);
        }
    }

    pub(crate) fn has_abbreviation_index(&self) -> bool {
        self.abbreviation_index.is_some()
    }

    pub(crate) fn abbreviation_label(syllable: &str) -> Option<u16> {
        cloudleaf_pinyin::legal_syllables()
            .binary_search(&syllable)
            .ok()
            .map(|id| u16::try_from(id).expect("规范音节表长度有限"))
    }

    pub(crate) fn abbreviation_jump(&self, node: usize, label: u16) -> Option<Option<usize>> {
        let base = self.abbreviation_index.as_ref()?.follow(node, label)?;
        // 用户覆盖只增加连接。基表命中仍有效，基表缺失时查询覆盖后的 Trie。
        if base.is_some() || self.base_memory.is_none() {
            Some(base)
        } else {
            None
        }
    }

    pub fn memory_estimate(&self) -> LexiconMemory {
        if let Some(memory) = self.layered_memory() {
            return memory;
        }
        let mut owned = std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + self.entries.capacity() * std::mem::size_of::<Entry>()
            + self.trie.capacity() * std::mem::size_of::<TrieNode>()
            + self
                .abbreviation_index
                .as_ref()
                .map_or(0, |index| index.estimated_bytes());
        let mut tree_nodes = 0;
        for entry in &self.entries {
            owned += entry.id.capacity()
                + entry.pinyin.capacity()
                + entry.text.capacity()
                + entry.annotation.capacity()
                + entry.source.capacity()
                + entry.source_record_id.capacity()
                + entry.license_id.capacity()
                + entry.letters.capacity();
        }
        for node in &self.trie {
            owned +=
                (node.exact.capacity() + node.prefix.capacity()) * std::mem::size_of::<usize>();
            tree_nodes += small_btree_estimate(node.next.len(), 128, 224);
        }
        LexiconMemory {
            owned_capacity_bytes: owned,
            btree_node_estimate_bytes: tree_nodes,
            total_estimated_bytes: owned + tree_nodes,
        }
    }

    pub fn entries(&self) -> &crate::Entries {
        &self.entries
    }

    /// 从指定字节沿现有读音索引查找完整词条端点，不枚举同音词条桶。
    pub fn exact_pinyin_ends<'a>(
        &'a self,
        ascii: &'a [u8],
        start: usize,
    ) -> impl Iterator<Item = usize> + 'a {
        let mut node = 0;
        ascii
            .iter()
            .enumerate()
            .skip(start)
            .map_while(move |(position, byte)| {
                node = *self.trie[node].next.get(byte)?;
                Some((position + 1, self.trie[node].exact.is_empty()))
            })
            .filter_map(|(end, empty)| (!empty).then_some(end))
    }

    pub fn trie_nodes(&self) -> usize {
        self.trie.len()
    }
}

// Rust1.90 BTree的B=6、叶最多11键，非根最少5键。Trie ASCII子节点最多26键，
// 故这里只有叶或一层内部根；按对齐上取整的节点尺寸估算。
// 该值不含allocator私有元数据或碎片，升级工具链时须重新核对，不能当作OS硬内存限制。
fn small_btree_estimate(keys: usize, leaf_bytes: usize, internal_bytes: usize) -> usize {
    match keys {
        0 => 0,
        1..=11 => leaf_bytes,
        _ => internal_bytes + ((keys + 1) / 6) * leaf_bytes,
    }
}

#[cfg(test)]
mod compact_capacity_tests {
    use super::*;

    #[test]
    fn prepared_abbreviations_share_base_and_check_new_user_connections() {
        let header = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n";
        let base = format!("{header}a\tni hao\t你好\t\tunknown\t\tfixture\ta\tMIT\n");
        let user = format!(
            "{header}user:b\tni hai\t你还\t\tunknown\t\tuser\tuser:b\tLicenseRef-User-Private\n"
        );
        let mut lexicon = Lexicon::from_tsv(&base).unwrap();
        let before = lexicon.memory_estimate().total_estimated_bytes;
        lexicon.prepare_abbreviation_index(before);
        assert!(!lexicon.has_abbreviation_index());
        assert_eq!(lexicon.memory_estimate().total_estimated_bytes, before);
        lexicon.prepare_abbreviation_index(192 * 1024 * 1024);
        let index = lexicon.abbreviation_index.as_ref().unwrap();
        assert_eq!(
            lexicon.memory_estimate().total_estimated_bytes,
            before + index.estimated_bytes()
        );

        let ni = Lexicon::abbreviation_label("ni").unwrap();
        let hao = Lexicon::abbreviation_label("hao").unwrap();
        let hai = Lexicon::abbreviation_label("hai").unwrap();
        let ni_node = lexicon.abbreviation_jump(0, ni).flatten().unwrap();
        assert_eq!(lexicon.abbreviation_jump(ni_node, hai), Some(None));
        let learned = BTreeMap::from([("a".into(), 3)]);
        let plain_layer = Lexicon::from_tsv(&base)
            .unwrap()
            .with_user_layer(&user, &learned)
            .unwrap();
        let layer = lexicon.with_user_layer(&user, &learned).unwrap();
        assert!(layer.shares_base_with(&lexicon));
        assert!(Arc::ptr_eq(
            layer.abbreviation_index.as_ref().unwrap(),
            index
        ));
        assert_eq!(
            layer.incremental_estimated_bytes(),
            plain_layer.incremental_estimated_bytes()
        );
        assert_eq!(layer.user_preference(0), 3);
        assert_eq!(layer.abbreviation_jump(ni_node, hai), None);
        assert_eq!(
            layer.abbreviation_jump(ni_node, hao),
            lexicon.abbreviation_jump(ni_node, hao)
        );
    }

    #[test]
    fn prepared_abbreviations_preserve_every_canonical_trie_transition() {
        let text = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\na\txi an\t西安\t\tunknown\t\tfixture\ta\tMIT\nb\txian\t先\t\tunknown\t\tfixture\tb\tMIT\nc\tzhong wen\t中文\t\tunknown\t\tfixture\tc\tMIT\n";
        let mut lexicon = Lexicon::from_tsv(text).unwrap();
        lexicon.prepare_abbreviation_index(192 * 1024 * 1024);
        assert!(lexicon.has_abbreviation_index());
        for node in 0..lexicon.trie.len() {
            for syllable in cloudleaf_pinyin::legal_syllables() {
                let label = Lexicon::abbreviation_label(syllable).unwrap();
                let baseline = syllable
                    .bytes()
                    .try_fold(node, |at, label| lexicon.trie[at].next.get(&label).copied());
                assert_eq!(lexicon.abbreviation_jump(node, label), Some(baseline));
            }
        }
    }

    #[test]
    fn loaded_immutable_index_does_not_keep_growth_slack() {
        let syllables = [
            "a", "ai", "an", "ang", "ao", "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng",
        ];
        let mut text = "# cloudleaf-lexicon-v2\nid\tpinyin\ttext\tfrequency\tfrequency_kind\tannotation\tsource\tsource_record_id\tlicense_id\n".to_owned();
        for (index, syllable) in syllables.iter().enumerate() {
            text.push_str(&format!(
                "id-{index}\t{syllable} a\t词{index}\t\tunknown\t\tfixture\tid-{index}\tMIT\n"
            ));
        }
        let lexicon = Lexicon::from_tsv(&text).unwrap();
        assert_eq!(lexicon.entries.capacity(), lexicon.entries.len());
        assert_eq!(lexicon.trie.capacity(), lexicon.trie.len());
        for entry in &lexicon.entries {
            assert_eq!(entry.letters.capacity(), entry.letters.len());
        }
        for node in &lexicon.trie {
            assert_eq!(node.exact.capacity(), node.exact.len());
            assert_eq!(node.prefix.capacity(), node.prefix.len());
        }
    }
}

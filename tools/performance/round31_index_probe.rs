//! 固定词典上的首字母检索和规范音节跳转对照。
use cloudleaf_pinyin::{BaseMatch, PinyinScheme, SchemeConfig, interpret, legal_syllables};
use cloudleaf_search::Lexicon;
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

const LIMIT: usize = 200_000;
const MAX_ARCS: usize = 16;
const NONE: u16 = u16::MAX;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Allocator;
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // 仅记录成功分配，保留 std 分配器对齐与释放约定。
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            PEAK.fetch_max(
                LIVE.fetch_add(layout.size(), Relaxed) + layout.size(),
                Relaxed,
            );
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // 指针与布局来自同一分配器。
        unsafe { System.dealloc(pointer, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[derive(Default)]
struct ByteNode {
    children: BTreeMap<u8, u32>,
    terminal: Vec<(u32, u128)>,
}

#[derive(Clone)]
struct AlphabetNode {
    children: [u16; 26],
    terminal: u16,
}

impl Default for AlphabetNode {
    fn default() -> Self {
        Self {
            children: [NONE; 26],
            terminal: NONE,
        }
    }
}

fn alphabet(syllables: &[&str]) -> Vec<AlphabetNode> {
    let mut rows = vec![AlphabetNode::default()];
    for (id, syllable) in syllables.iter().enumerate() {
        let mut parent = 0;
        for byte in syllable.bytes() {
            let slot = usize::from(byte - b'a');
            let mut child = rows[parent].children[slot];
            if child == NONE {
                child = u16::try_from(rows.len()).unwrap();
                rows.push(AlphabetNode::default());
                rows[parent].children[slot] = child;
            }
            parent = usize::from(child);
        }
        rows[parent].terminal = u16::try_from(id).unwrap();
    }
    rows
}

fn byte_trie(lexicon: &Lexicon) -> Vec<ByteNode> {
    let mut rows = vec![ByteNode::default()];
    for (index, entry) in lexicon.entries().iter().enumerate() {
        let mut boundaries = 0_u128;
        let mut parent = 0_u32;
        let mut letters = 0;
        for syllable in entry.pinyin.split(' ') {
            if letters > 0 {
                boundaries |= 1 << letters;
            }
            for byte in syllable.bytes() {
                let child = match rows[parent as usize].children.get(&byte) {
                    Some(&child) => child,
                    None => {
                        let child = u32::try_from(rows.len()).unwrap();
                        rows.push(ByteNode::default());
                        rows[parent as usize].children.insert(byte, child);
                        child
                    }
                };
                parent = child;
                letters += 1;
            }
        }
        rows[parent as usize]
            .terminal
            .push((u32::try_from(index).unwrap(), boundaries));
    }
    rows
}

#[derive(Clone, Copy)]
struct Jump {
    syllable: u16,
    target: u32,
}

struct SyllableTrie {
    offsets: Vec<u32>,
    jumps: Vec<Jump>,
}

impl SyllableTrie {
    fn new(trie: &[ByteNode], alphabet: &[AlphabetNode]) -> Self {
        let mut offsets = Vec::with_capacity(trie.len() + 1);
        let mut jumps = Vec::new();
        for start in 0..trie.len() {
            offsets.push(u32::try_from(jumps.len()).unwrap());
            Self::collect(trie, start, alphabet, 0, &mut jumps);
            let start = *offsets.last().unwrap() as usize;
            assert!(
                jumps[start..]
                    .windows(2)
                    .all(|pair| pair[0].syllable < pair[1].syllable)
            );
        }
        offsets.push(u32::try_from(jumps.len()).unwrap());
        jumps.shrink_to_fit();
        Self { offsets, jumps }
    }

    fn collect(
        trie: &[ByteNode],
        node: usize,
        alphabet: &[AlphabetNode],
        symbol: usize,
        jumps: &mut Vec<Jump>,
    ) {
        for (&byte, &target) in &trie[node].children {
            let label = alphabet[symbol].children[usize::from(byte - b'a')];
            if label == NONE {
                continue;
            }
            let syllable = alphabet[usize::from(label)].terminal;
            if syllable != NONE {
                jumps.push(Jump { syllable, target });
            }
            Self::collect(trie, target as usize, alphabet, usize::from(label), jumps);
        }
    }

    fn follow(&self, node: u32, syllable: u16) -> Option<u32> {
        let at = node as usize;
        let row = &self.jumps[self.offsets[at] as usize..self.offsets[at + 1] as usize];
        row.binary_search_by_key(&syllable, |jump| jump.syllable)
            .ok()
            .map(|i| row[i].target)
    }
}

fn follow(trie: &[ByteNode], mut node: u32, syllable: &str, mut step: impl FnMut()) -> Option<u32> {
    for byte in syllable.bytes() {
        step();
        node = *trie[node as usize].children.get(&byte)?;
    }
    Some(node)
}

type Key = (usize, usize, u32);

#[derive(Clone, Copy)]
struct State {
    position: usize,
    node: u32,
    letters: usize,
    boundaries: u128,
    arc_ids: [u16; MAX_ARCS],
    depth: usize,
}

impl State {
    fn root(position: usize) -> Self {
        Self {
            position,
            node: 0,
            letters: 0,
            boundaries: 0,
            arc_ids: [0; MAX_ARCS],
            depth: 0,
        }
    }
}

struct Observation {
    visits: usize,
    byte_steps: usize,
    successful: usize,
    terminals: usize,
    boundary_rejected: usize,
    cap: bool,
    paths: BTreeSet<(Key, [u16; MAX_ARCS])>,
}

type InitialPostings<'a> = BTreeMap<Vec<u8>, Vec<(u32, &'a str)>>;

fn initials(lexicon: &Lexicon) -> InitialPostings<'_> {
    let mut output = InitialPostings::new();
    for (index, entry) in lexicon.entries().iter().enumerate() {
        let key = entry.pinyin.split(' ').map(|x| x.as_bytes()[0]).collect();
        output
            .entry(key)
            .or_default()
            .push((u32::try_from(index).unwrap(), &entry.pinyin));
    }
    output
}

fn direct(
    initials: &InitialPostings<'_>,
    graph: &cloudleaf_pinyin::PhoneticHypotheses,
) -> (BTreeSet<(Key, [u16; MAX_ARCS])>, usize, usize) {
    let first: BTreeMap<_, _> = graph
        .arcs
        .iter()
        .enumerate()
        .filter(|(_, arc)| arc.base == BaseMatch::Abbreviation && arc.end == arc.start + 1)
        .map(|(id, arc)| {
            (
                (arc.start, arc.syllable.as_str()),
                u16::try_from(id + 1).unwrap(),
            )
        })
        .collect();
    let mut output = BTreeSet::new();
    let mut probes = 0;
    let mut postings = 0;
    let raw = graph.keys.as_bytes();
    for start in 0..raw.len() {
        for end in start + 1..=raw.len().min(start + MAX_ARCS) {
            probes += 1;
            let Some(ids) = initials.get(&raw[start..end]) else {
                continue;
            };
            for &(entry, reading) in ids {
                postings += 1;
                let mut arc_ids = [0; MAX_ARCS];
                for (offset, syllable) in reading.split(' ').enumerate() {
                    let Some(&arc) = first.get(&(start + offset, syllable)) else {
                        break;
                    };
                    arc_ids[offset] = arc;
                }
                if arc_ids[end - start - 1] != 0 {
                    output.insert(((start, end, entry), arc_ids));
                }
            }
        }
    }
    (output, probes, postings)
}

fn walk(
    trie: &[ByteNode],
    jumps: &SyllableTrie,
    graph: &cloudleaf_pinyin::PhoneticHypotheses,
    only_single_key: bool,
    mut tape: Option<&mut Vec<(u32, u16)>>,
) -> Observation {
    let mut by_start = vec![Vec::new(); graph.keys.len()];
    let labels = legal_syllables();
    for (index, arc) in graph.arcs.iter().enumerate() {
        if !only_single_key || (arc.base == BaseMatch::Abbreviation && arc.end == arc.start + 1) {
            by_start[arc.start].push((
                index,
                arc,
                labels.binary_search(&arc.syllable.as_str()).unwrap() as u16,
            ));
        }
    }
    let mut result = Observation {
        visits: 0,
        byte_steps: 0,
        successful: 0,
        terminals: 0,
        boundary_rejected: 0,
        cap: false,
        paths: BTreeSet::new(),
    };
    for start in (0..graph.keys.len()).rev() {
        let mut pending = vec![State::root(start)];
        while let Some(state) = pending.pop() {
            result.visits += 1;
            for &(id, arc, label) in &by_start[state.position] {
                result.visits += 1;
                if result.visits > LIMIT {
                    result.cap = true;
                    return result;
                }
                let hit = follow(trie, state.node, &arc.syllable, || result.byte_steps += 1);
                assert_eq!(hit, jumps.follow(state.node, label));
                if let Some(tape) = tape.as_mut() {
                    tape.push((state.node, label));
                }
                let Some(node) = hit else { continue };
                result.successful += 1;
                let mut next = state;
                next.position = arc.end;
                next.node = node;
                next.letters += arc.syllable.len();
                next.arc_ids[next.depth] = u16::try_from(id + 1).unwrap();
                next.depth += 1;
                let row = &trie[node as usize];
                for &(entry, boundaries) in &row.terminal {
                    result.terminals += 1;
                    if boundaries == next.boundaries {
                        result.paths.insert(((start, arc.end, entry), next.arc_ids));
                    } else {
                        result.boundary_rejected += 1;
                    }
                }
                if next.position < graph.keys.len()
                    && next.depth < MAX_ARCS
                    && !row.children.is_empty()
                {
                    next.boundaries |= 1 << next.letters;
                    pending.push(next);
                }
            }
        }
    }
    result
}

fn measure_build<T>(name: &str, build: impl FnOnce() -> T) -> T {
    let prior = LIVE.load(Relaxed);
    PEAK.store(prior, Relaxed);
    let started = Instant::now();
    let result = build();
    let elapsed = started.elapsed().as_nanos();
    let owned = LIVE.load(Relaxed) - prior;
    let peak = PEAK.load(Relaxed) - prior;
    println!("BUILD\t{name}\t{elapsed}\t{owned}\t{peak}");
    result
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [source, cases] = args.as_slice() else {
        return Err("需要词典与输入案例 TSV".into());
    };
    let source = std::fs::read_to_string(source)?;
    let lexicon = measure_build("lexicon", || Lexicon::from_tsv(&source))?;
    let trie = measure_build("letter-trie", || byte_trie(&lexicon));
    let labels = legal_syllables();
    let alphabet = measure_build("legal-syllables", || alphabet(labels));
    let jumps = measure_build("syllable-trie", || SyllableTrie::new(&trie, &alphabet));
    let initials = measure_build("initials", || initials(&lexicon));
    let real_nodes = lexicon.trie_nodes();
    assert_eq!(real_nodes, trie.len());
    println!(
        "SIZE\t{}\t{real_nodes}\t{}\t{}\t{}\t{}\t{}",
        lexicon.entries().len(),
        alphabet.len(),
        jumps.jumps.len(),
        jumps.offsets.len(),
        initials.len(),
        lexicon.memory_estimate().total_estimated_bytes
    );
    let config = SchemeConfig {
        scheme: PinyinScheme::AbbreviatedPinyin,
        ..SchemeConfig::default()
    };
    let mut tape = Vec::new();
    let cases = std::fs::read_to_string(cases)?;
    for line in cases
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let (id, raw) = line.split_once('\t').ok_or("案例需要 ID 与输入")?;
        let phonetic = interpret(raw, &config)?;
        if phonetic.budget.is_some() || phonetic.waiting {
            println!("SKIP\t{id}");
            continue;
        }
        let begin = tape.len();
        let all = walk(&trie, &jumps, &phonetic, false, Some(&mut tape));
        let pure = walk(&trie, &jumps, &phonetic, true, None);
        let (direct, probes, postings) = direct(&initials, &phonetic);
        if pure.cap {
            assert!(pure.paths.is_subset(&direct), "{id} capped");
        } else {
            assert_eq!(pure.paths, direct, "{id}");
        }
        let exact_only = all.paths.difference(&direct).count();
        println!(
            "CASE\t{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            raw.len(),
            phonetic.arcs.len(),
            all.visits,
            tape.len() - begin,
            all.byte_steps,
            all.successful,
            all.terminals,
            all.boundary_rejected,
            all.paths.len(),
            direct.len(),
            exact_only,
            all.cap,
            pure.cap
        );
        println!("DIRECT\t{id}\t{probes}\t{postings}");
    }
    println!("LOOKUPS\t{}", tape.len());
    for order in [false, true, false, true] {
        let mut results = Vec::new();
        for indexed in [order, !order] {
            let start = Instant::now();
            let mut checksum = 0_u64;
            if indexed {
                for &(node, label) in black_box(&tape) {
                    checksum += u64::from(jumps.follow(node, label).unwrap_or(0));
                }
            } else {
                for &(node, label) in black_box(&tape) {
                    checksum += u64::from(
                        follow(&trie, node, labels[usize::from(label)], || {}).unwrap_or(0),
                    );
                }
            }
            println!(
                "TIME\t{indexed}\t{}\t{checksum}",
                start.elapsed().as_nanos()
            );
            results.push(checksum);
        }
        assert_eq!(results[0], results[1]);
    }
    Ok(())
}

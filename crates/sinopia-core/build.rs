//! Compile the vendored TeX patterns once on the host. Reading a dictionary
//! on the device needs neither a parser nor a heap-resident trie.
use std::{collections::BTreeMap, env, fs, path::PathBuf};

#[derive(Default)]
struct Node {
    children: BTreeMap<u8, Node>,
    weights: Vec<u8>,
}

impl Node {
    fn insert(&mut self, pattern: &str, exception: bool) {
        let mut node = self;
        let ordinary = if exception { 8 } else { 0 };
        let mut weights = vec![ordinary];
        for byte in pattern.bytes() {
            match byte {
                b'0'..=b'9' => *weights.last_mut().unwrap() = byte - b'0',
                b'-' if exception => *weights.last_mut().unwrap() = 9,
                _ => {
                    node = node.children.entry(byte).or_default();
                    weights.push(ordinary);
                }
            }
        }
        // Duplicate patterns take the maximum at each boundary.
        node.weights.resize(weights.len(), 0);
        for (a, b) in node.weights.iter_mut().zip(weights) {
            *a = (*a).max(b);
        }
    }

    // A node is a count followed by contiguous five-byte edges. Child and
    // score indices are little-endian u16s. Identical score vectors share space.
    fn emit(
        &self,
        edges: &mut Vec<[u8; 5]>,
        pool: &mut Vec<u8>,
        ids: &mut BTreeMap<Vec<u8>, u16>,
    ) -> u16 {
        if self.children.is_empty() {
            return 0;
        }
        let base = edges.len();
        edges.push([self.children.len().try_into().unwrap(), 0, 0, 0, 0]);
        edges.resize(edges.len() + self.children.len(), [0; 5]);
        for (i, (&byte, child)) in self.children.iter().enumerate() {
            let [a, b] = child.emit(edges, pool, ids).to_le_bytes();
            let score = *ids.entry(child.weights.clone()).or_insert_with(|| {
                let id = u16::try_from(pool.len()).unwrap();
                pool.push(child.weights.len().try_into().unwrap());
                pool.extend(&child.weights);
                id
            });
            let [c, d] = score.to_le_bytes();
            edges[base + 1 + i] = [byte, a, b, c, d];
        }
        base.try_into().unwrap()
    }
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for lang in ["en-us", "en-gb", "es", "fr"] {
        let file = format!("patterns/{lang}.tex");
        println!("cargo:rerun-if-changed={file}");
        let input = fs::read_to_string(file).unwrap();
        let data = input
            .lines()
            .map(|s| s.split('%').next().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let mut trie = Node::default();
        let body = |s: &str| {
            data.split_once(s)
                .map(|(_, tail)| tail.split_once('}').unwrap().0)
        };
        for p in body("\\patterns{").unwrap().split_whitespace() {
            trie.insert(p, false);
        }
        for word in body("\\hyphenation{").unwrap_or("").split_whitespace() {
            trie.insert(&format!(".{word}."), true);
        }
        let mut edges = Vec::new();
        let mut pool = Vec::new();
        trie.emit(&mut edges, &mut pool, &mut BTreeMap::new());
        // Keep the original notices with the tables, including in standalone
        // firmware. No score offset points into this trailer.
        let (notice, _) = input.split_once("% hyphenmins:").unwrap();
        assert!(notice.contains("% copyright:") && notice.contains("% licence:"));
        pool.extend_from_slice(notice.as_bytes());
        fs::write(out.join(format!("{lang}.edges")), edges.as_flattened()).unwrap();
        fs::write(out.join(format!("{lang}.scores")), pool).unwrap();
    }
}

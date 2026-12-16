use nkg_text_engine::TextDocument;
use std::{
    io::Write,
    ops::Range,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const SAVE_BUFFER_BYTES: usize = 1024 * 1024;

type Tree = Arc<Node>;
type Root = Option<Tree>;

#[derive(Clone)]
enum Storage {
    Original,
    Added(Arc<str>),
}

enum Contents {
    Piece { storage: Storage, start: u64 },
    Branch { left: Tree, right: Tree },
}

// Immutable AVL rope. Only the paths to the edit boundaries change between revisions.
struct Node {
    contents: Contents,
    len: u64,
    height: u8,
    // End of the last original span, in source and subtree coordinates. A zero
    // source end means there is no original span (pieces are always nonempty).
    last_original: (u64, u64),
}

impl Node {
    fn piece(storage: Storage, start: u64, len: u64) -> Tree {
        debug_assert!(len > 0);
        let last_original = match storage {
            Storage::Original => (start + len, len),
            Storage::Added(_) => (0, 0),
        };
        Arc::new(Self {
            contents: Contents::Piece { storage, start },
            len,
            height: 1,
            last_original,
        })
    }

    fn branch(left: Tree, right: Tree) -> Tree {
        let (end, local) = right.last_original;
        Arc::new(Self {
            len: left.len + right.len,
            height: 1 + left.height.max(right.height),
            last_original: if end == 0 {
                left.last_original
            } else {
                (end, left.len + local)
            },
            contents: Contents::Branch { left, right },
        })
    }

    fn children(&self) -> (&Tree, &Tree) {
        match &self.contents {
            Contents::Branch { left, right } => (left, right),
            Contents::Piece { .. } => unreachable!("rotation requires an internal node"),
        }
    }

    fn balanced(left: Tree, right: Tree) -> Tree {
        if left.height > right.height + 1 {
            let (a, b) = left.children();
            if a.height >= b.height {
                return Self::branch(a.clone(), Self::branch(b.clone(), right));
            }
            let (b1, b2) = b.children();
            return Self::branch(
                Self::branch(a.clone(), b1.clone()),
                Self::branch(b2.clone(), right),
            );
        }
        if right.height > left.height + 1 {
            let (a, b) = right.children();
            if b.height >= a.height {
                return Self::branch(Self::branch(left, a.clone()), b.clone());
            }
            let (a1, a2) = a.children();
            return Self::branch(
                Self::branch(left, a1.clone()),
                Self::branch(a2.clone(), b.clone()),
            );
        }
        Self::branch(left, right)
    }

    fn join(left: Tree, right: Tree) -> Tree {
        if left.height > right.height + 1 {
            let (a, b) = left.children();
            Self::balanced(a.clone(), Self::join(b.clone(), right))
        } else if right.height > left.height + 1 {
            let (a, b) = right.children();
            Self::balanced(Self::join(left, a.clone()), b.clone())
        } else {
            Self::branch(left, right)
        }
    }

    fn slice(tree: &Tree, start: u64, end: u64) -> Root {
        if start == end {
            return None;
        }
        if start == 0 && end == tree.len {
            return Some(tree.clone());
        }
        match &tree.contents {
            Contents::Piece {
                storage,
                start: base,
            } => Some(Self::piece(storage.clone(), base + start, end - start)),
            Contents::Branch { left, right } => {
                if end <= left.len {
                    Self::slice(left, start, end)
                } else if start >= left.len {
                    Self::slice(right, start - left.len, end - left.len)
                } else {
                    concat(
                        Self::slice(left, start, left.len),
                        Self::slice(right, 0, end - left.len),
                    )
                }
            }
        }
    }

    // Caller has already bounded the entire output slice to this subtree.
    fn read(&self, doc: &TextDocument, start: u64, out: &mut [u8]) -> Result<(), String> {
        match &self.contents {
            Contents::Piece {
                storage,
                start: base,
            } => match storage {
                Storage::Original => {
                    let at = base + start;
                    let read = doc.source().read_at(at, out).map_err(|e| e.to_string())?;
                    if read != out.len() {
                        return Err(format!("原文件在字节 {} 提前结束", at + read as u64));
                    }
                }
                Storage::Added(text) => {
                    let at = (base + start) as usize;
                    out.copy_from_slice(&text.as_bytes()[at..at + out.len()]);
                }
            },
            Contents::Branch { left, right } => {
                let left_bytes = left.len.saturating_sub(start).min(out.len() as u64) as usize;
                let (before, after) = out.split_at_mut(left_bytes);
                if !before.is_empty() {
                    left.read(doc, start, before)?;
                }
                if !after.is_empty() {
                    right.read(doc, start.saturating_sub(left.len), after)?;
                }
            }
        }
        Ok(())
    }
}

fn concat(left: Root, right: Root) -> Root {
    match (left, right) {
        (Some(left), Some(right)) => Some(Node::join(left, right)),
        (left, right) => left.or(right),
    }
}

#[derive(Clone)]
struct Version {
    root: Root,
    revision: u64,
    // Caret on either side of the edit which created this version.
    before: u64,
    after: u64,
}

#[derive(Clone)]
pub(super) struct Draft {
    document: Arc<TextDocument>,
    history: Arc<Vec<Version>>,
    current: usize,
    next_revision: Arc<AtomicU64>,
}

impl Draft {
    pub(super) fn new(document: Arc<TextDocument>) -> Self {
        let root =
            (!document.is_empty()).then(|| Node::piece(Storage::Original, 0, document.len()));
        Self {
            document,
            history: Arc::new(vec![Version {
                root,
                revision: 0,
                before: 0,
                after: 0,
            }]),
            current: 0,
            next_revision: Arc::new(AtomicU64::new(0)),
        }
    }

    fn root(&self) -> &Root {
        &self.history[self.current].root
    }

    pub(super) fn len(&self) -> u64 {
        self.root().as_ref().map_or(0, |root| root.len)
    }

    pub(super) fn revision(&self) -> u64 {
        self.history[self.current].revision
    }

    pub(super) fn dirty(&self) -> bool {
        self.revision() != 0
    }

    fn check_source(&self) -> Result<(), String> {
        self.document
            .source()
            .ensure_unchanged()
            .map_err(|e| e.to_string())
    }

    pub(super) fn read(&self, start: u64, out: &mut [u8]) -> Result<usize, String> {
        let count = self.len().saturating_sub(start).min(out.len() as u64) as usize;
        if count != 0 {
            self.check_source()?;
            self.root()
                .as_ref()
                .unwrap()
                .read(&self.document, start, &mut out[..count])?;
        }
        Ok(count)
    }

    // Original pieces stay in source order. Descend directly to the first one
    // whose end is past the target; remember its predecessor across deletions.
    pub(super) fn offset_from_source(&self, original: u64) -> u64 {
        if original >= self.document.len() {
            return self.len();
        }
        let mut previous = (0, 0);
        let mut next = (self.document.len(), self.len());
        let mut base = 0;
        let mut cursor = self.root().as_deref();
        while let Some(node) = cursor {
            let (end, local) = node.last_original;
            if end <= original {
                if end != 0 {
                    previous = (end, base + local);
                }
                break;
            }
            match &node.contents {
                Contents::Piece { start, .. } => {
                    if original >= *start {
                        return base + (original - start);
                    }
                    next = (*start, base);
                    break;
                }
                Contents::Branch { left, right } => {
                    let (end, local) = left.last_original;
                    if end > original {
                        cursor = Some(left);
                    } else {
                        if end != 0 {
                            previous = (end, base + local);
                        }
                        base += left.len;
                        cursor = Some(right);
                    }
                }
            }
        }
        if original - previous.0 <= next.0 - original {
            previous.1
        } else {
            next.1
        }
    }

    // An isolated invalid byte is editable as one display unit. Only reject a
    // boundary inside a *valid* scalar; a stray continuation byte has no lead.
    fn is_char_boundary(&self, root: &Tree, at: u64) -> Result<bool, String> {
        let start = at.saturating_sub(3);
        let end = at.saturating_add(3).min(root.len);
        let mut bytes = [0u8; 6];
        let bytes = &mut bytes[..(end - start) as usize];
        root.read(&self.document, start, bytes)?;
        let pos = (at - start) as usize;
        if bytes[pos] & 0xc0 != 0x80 {
            return Ok(true);
        }
        for i in 0..pos {
            let width = match bytes[i] {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => continue,
            };
            if i + width > pos
                && bytes
                    .get(i..i + width)
                    .is_some_and(|s| std::str::from_utf8(s).is_ok())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn replace(&mut self, range: Range<u64>, text: &str) -> Result<(), String> {
        let len = self.len();
        if range.start > range.end || range.end > len {
            return Err(format!(
                "编辑范围超出草稿：{}..{}（共 {len} 字节）",
                range.start, range.end
            ));
        }
        let inserted = text.len() as u64;
        (len - (range.end - range.start))
            .checked_add(inserted)
            .ok_or("草稿长度超出上限")?;
        if range.is_empty() && text.is_empty() {
            return Ok(());
        }
        self.check_source()?;
        let mut left = None;
        let mut right = None;
        if let Some(root) = self.root() {
            for at in [
                Some(range.start),
                (range.end != range.start).then_some(range.end),
            ]
            .into_iter()
            .flatten()
            {
                if at != 0 && at < len && !self.is_char_boundary(root, at)? {
                    return Err(format!("编辑位置 {at} 位于 UTF-8 字符内部"));
                }
            }
            left = Node::slice(root, 0, range.start);
            right = Node::slice(root, range.end, len);
        }
        let revision = self
            .next_revision
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| "草稿版本号超出上限")?
            + 1;
        let middle =
            (!text.is_empty()).then(|| Node::piece(Storage::Added(Arc::from(text)), 0, inserted));
        let version = Version {
            root: concat(concat(left, middle), right),
            revision,
            before: range.end,
            after: range.start + inserted,
        };
        self.current += 1;
        let history = Arc::make_mut(&mut self.history);
        history.truncate(self.current);
        history.push(version);
        Ok(())
    }

    pub(super) fn undo(&mut self) -> Option<u64> {
        if self.current == 0 {
            return None;
        }
        let caret = self.history[self.current].before;
        self.current -= 1;
        Some(caret)
    }

    pub(super) fn redo(&mut self) -> Option<u64> {
        if self.current + 1 == self.history.len() {
            return None;
        }
        self.current += 1;
        Some(self.history[self.current].after)
    }

    pub(super) fn save_copy(
        &self,
        destination: &Path,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64, String> {
        let check_cancel = || {
            if cancel.load(Ordering::Acquire) {
                Err("保存已取消".to_string())
            } else {
                Ok(())
            }
        };
        check_cancel()?;
        self.check_source()?;
        let source = self
            .document
            .snapshot()
            .path
            .canonicalize()
            .map_err(|e| e.to_string())?;
        match destination.canonicalize() {
            Ok(path) if path == source => return Err("副本不能覆盖原文件".into()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| format!("无法创建临时输出文件：{e}"))?;
        let total = self.len();
        let mut written = 0;
        if let Some(root) = self.root() {
            let mut buffer = vec![0; total.min(SAVE_BUFFER_BYTES as u64) as usize];
            while written < total {
                check_cancel()?;
                let count = (total - written).min(buffer.len() as u64) as usize;
                root.read(&self.document, written, &mut buffer[..count])?;
                temporary
                    .write_all(&buffer[..count])
                    .map_err(|e| format!("写入副本失败：{e}"))?;
                written += count as u64;
                progress(written, total);
            }
        } else {
            progress(0, 0);
        }
        check_cancel()?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|e| format!("刷新副本失败：{e}"))?;
        self.check_source()?;
        check_cancel()?;
        temporary
            .persist(destination)
            .map_err(|e| format!("提交副本失败：{}", e.error))?;
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Seek, SeekFrom},
    };

    fn fixture(text: &str) -> (tempfile::TempDir, Draft) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.txt");
        fs::write(&path, text).unwrap();
        let draft = Draft::new(TextDocument::open(path).unwrap());
        (dir, draft)
    }

    fn contents(draft: &Draft) -> String {
        let mut bytes = vec![0; draft.len() as usize];
        assert_eq!(draft.read(0, &mut bytes).unwrap(), bytes.len());
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn edits_across_pieces_and_restores_revisions() {
        let (_dir, mut draft) = fixture("0123\r\n4567");
        draft.replace(2..4, "你好").unwrap();
        let first = draft.revision();
        draft.replace(10..10, "extra\n").unwrap();
        let snapshot = draft.clone();
        draft.replace(5..13, "\n").unwrap();
        let last = draft.revision();
        assert_eq!(contents(&draft), "01你\nra\n4567");
        assert_eq!(draft.undo(), Some(13));
        assert_eq!(draft.revision(), snapshot.revision());
        assert_eq!(contents(&draft), contents(&snapshot));
        assert_eq!(draft.undo(), Some(10));
        assert_eq!(draft.revision(), first);
        assert_eq!(draft.undo(), Some(4));
        assert!(!draft.dirty());
        assert_eq!(draft.undo(), None);
        assert_eq!(draft.redo(), Some(8));
        assert_eq!(draft.redo(), Some(16));
        assert_eq!(draft.redo(), Some(6));
        assert_eq!(draft.revision(), last);
        draft.undo();
        draft.replace(0..draft.len(), "新").unwrap();
        assert!(draft.revision() > last);
        assert_eq!(draft.redo(), None);
        assert!(draft.replace(1..2, "").is_err());
        assert!(draft.replace(0..u64::MAX, "").is_err());
        assert_eq!(contents(&draft), "新");
        assert_eq!(contents(&snapshot), "01你好\r\nextra\n4567");
    }

    #[test]
    fn maps_source_search_positions_across_replacements() {
        let (_dir, mut draft) = fixture("0123456789");
        draft.replace(2..8, "abc").unwrap();
        draft.replace(0..0, "++").unwrap();
        for (original, edited) in [
            (0, 2),
            (1, 3),
            (2, 4),
            (5, 4),
            (7, 7),
            (8, 7),
            (9, 8),
            (10, 9),
        ] {
            assert_eq!(draft.offset_from_source(original), edited);
        }
    }

    #[test]
    fn reads_arbitrary_ranges_after_repeated_inserts_and_deletions() {
        let (_dir, mut draft) = fixture("");
        let mut expected = String::new();
        for step in 0..180 {
            let at = match step % 3 {
                0 => expected.len(),
                1 => 0,
                _ => expected.len() / 2,
            };
            draft.replace(at as u64..at as u64, "abc").unwrap();
            expected.insert_str(at, "abc");
        }
        for step in 0..48 {
            let at = step * 13 % (expected.len() - 7);
            draft.replace(at as u64..(at + 7) as u64, "").unwrap();
            expected.replace_range(at..at + 7, "");
        }
        let mut buffer = [0; 17];
        for at in (0..=expected.len()).step_by(7) {
            let count = draft.read(at as u64, &mut buffer).unwrap();
            assert_eq!(
                &buffer[..count],
                &expected.as_bytes()[at..(at + 17).min(expected.len())]
            );
        }
        assert_eq!(draft.read(u64::MAX, &mut buffer).unwrap(), 0);
        draft.replace(0..draft.len(), "").unwrap();
        assert_eq!(draft.len(), 0);
        assert_eq!(draft.undo(), Some(expected.len() as u64));
        assert_eq!(contents(&draft), expected);
    }

    #[test]
    fn edits_across_a_hundred_gib_without_materializing_the_hole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sparse.txt");
        fs::write(&path, b"A").unwrap();
        #[cfg(windows)]
        let sparse = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&path)
            .status()
            .is_ok_and(|status| status.success());
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        #[cfg(unix)]
        let sparse = {
            use std::os::unix::fs::MetadataExt;
            file.seek(SeekFrom::Start(1024 * 1024)).unwrap();
            file.write_all(b"x").unwrap();
            file.sync_all().unwrap();
            file.metadata().unwrap().blocks() * 512 < 1024 * 1024
        };
        #[cfg(not(any(windows, unix)))]
        let sparse = false;
        let end = if sparse { (100_u64 << 30) + 17 } else { 4096 };
        file.set_len(1).unwrap();
        file.seek(SeekFrom::Start(end)).unwrap();
        file.write_all(b"Z").unwrap();
        drop(file);
        let mut draft = Draft::new(TextDocument::open(&path).unwrap());
        draft.replace(end..end, "尾").unwrap();
        let mut tail = [0; 5];
        assert_eq!(draft.read(end - 1, &mut tail).unwrap(), 5);
        assert_eq!(&tail[1..], "尾Z".as_bytes());
        draft.replace(1..end, "\n").unwrap();
        let output = dir.path().join("copy.txt");
        assert_eq!(
            draft
                .save_copy(&output, &AtomicBool::new(false), |_, _| {})
                .unwrap(),
            6
        );
        assert_eq!(fs::read(output).unwrap(), "A\n尾Z".as_bytes());
        assert_eq!(draft.undo(), Some(end));
        assert_eq!(draft.len(), end + 4);
    }

    #[test]
    fn saves_a_snapshot_in_blocks_without_publishing_partial_output() {
        let original = "m".repeat(SAVE_BUFFER_BYTES * 2);
        let (dir, mut draft) = fixture(&original);
        draft.replace(1..3, "test").unwrap();
        let snapshot = draft.clone();
        draft.replace(0..draft.len(), "later").unwrap();
        let output = dir.path().join("copy.txt");
        fs::write(&output, "old destination").unwrap();
        let cancel = AtomicBool::new(false);
        let result = snapshot.save_copy(&output, &cancel, |_, _| {
            cancel.store(true, Ordering::Release)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&output).unwrap(), b"old destination");
        cancel.store(false, Ordering::Release);
        let mut prior = 0;
        let saved = snapshot
            .save_copy(&output, &cancel, |done, total| {
                assert!(done > prior && done - prior <= SAVE_BUFFER_BYTES as u64);
                assert_eq!(total, snapshot.len());
                prior = done;
            })
            .unwrap();
        assert_eq!(saved, prior);
        let mut expected = original.clone();
        expected.replace_range(1..3, "test");
        assert_eq!(fs::read(&output).unwrap(), expected.as_bytes());
        let source = &snapshot.document.snapshot().path;
        assert!(snapshot.save_copy(source, &cancel, |_, _| {}).is_err());
        assert_eq!(fs::read(source).unwrap(), original.as_bytes());
        fs::write(&output, "keep me").unwrap();
        assert!(
            snapshot
                .save_copy(&output, &cancel, |done, total| {
                    if done == total {
                        fs::write(source, "changed").unwrap();
                    }
                })
                .is_err()
        );
        assert_eq!(fs::read(&output).unwrap(), b"keep me");
        assert!(snapshot.read(0, &mut [0]).is_err());
    }
}

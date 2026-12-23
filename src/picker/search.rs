use super::view::Kind;
use gtk::{gio, glib};
use std::{
    collections::{HashSet, VecDeque},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::UNIX_EPOCH,
};

const MAX_SUBFOLDER_RESULTS: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Match {
    pub tier: u8,
    pub score: i32,
    pub ranges: Vec<(usize, usize)>,
}

fn is_boundary(prev: Option<char>, curr: char) -> bool {
    match prev {
        None => true,
        Some(p) => {
            matches!(p, '/' | ' ' | '-' | '_' | '.' | '(' | '[')
                || (p.is_lowercase() && curr.is_uppercase())
        }
    }
}

fn merge_ranges(spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for &(start, end) in spans {
        if let Some(last) = merged.last_mut()
            && last.1 == start
        {
            last.1 = end;
            continue;
        }
        merged.push((start, end));
    }
    merged
}

/// Fuzzy match `needle` against `haystack`, ranking exact > prefix > substring > fuzzy
/// and returning UTF-8 byte ranges in `haystack` for matched characters.
pub(super) fn fuzzy_match(haystack: &str, needle: &str) -> Option<Match> {
    let needle = needle.trim();
    if needle.is_empty() {
        return None;
    }
    let q_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if q_chars.is_empty() {
        return None;
    }
    // Map each lowercased character back to its original UTF-8 byte range in `haystack`.
    let mut h_chars: Vec<(char, usize, usize, bool)> = Vec::with_capacity(haystack.len());
    let mut prev_orig = None;
    for (byte_idx, orig) in haystack.char_indices() {
        let end = byte_idx + orig.len_utf8();
        let boundary = is_boundary(prev_orig, orig);
        for (k, lc) in orig.to_lowercase().enumerate() {
            h_chars.push((lc, byte_idx, end, k == 0 && boundary));
        }
        prev_orig = Some(orig);
    }
    if q_chars.len() > h_chars.len() {
        return None;
    }

    let len_penalty = (h_chars.len() as i32).min(400);

    // 1. Exact full name or exact file stem match.
    let stem_char_len = haystack
        .rsplit_once('.')
        .filter(|(s, _)| !s.is_empty())
        .map(|(s, _)| s.chars().flat_map(char::to_lowercase).count());
    let full_exact =
        h_chars.len() == q_chars.len() && h_chars.iter().zip(&q_chars).all(|(h, &q)| h.0 == q);
    if full_exact {
        return Some(Match {
            tier: 4,
            score: 10_000,
            ranges: vec![(0, haystack.len())],
        });
    }
    if let Some(slen) = stem_char_len
        && slen == q_chars.len()
        && h_chars[..slen].iter().zip(&q_chars).all(|(h, &q)| h.0 == q)
    {
        let end = h_chars[slen - 1].2;
        return Some(Match {
            tier: 4,
            score: 9_800 - len_penalty,
            ranges: vec![(0, end)],
        });
    }

    // 2. Prefix match.
    if h_chars[..q_chars.len()]
        .iter()
        .zip(&q_chars)
        .all(|(h, &q)| h.0 == q)
    {
        let end = h_chars[q_chars.len() - 1].2;
        return Some(Match {
            tier: 3,
            score: 8_000 - len_penalty,
            ranges: vec![(0, end)],
        });
    }

    // 3. Contiguous substring match (prefer word-boundary occurrence, then earliest).
    let mut best_sub: Option<(i32, usize)> = None;
    for start in 0..=h_chars.len() - q_chars.len() {
        if h_chars[start..start + q_chars.len()]
            .iter()
            .zip(&q_chars)
            .all(|(h, &q)| h.0 == q)
        {
            let boundary_bonus = if h_chars[start].3 { 200 } else { 0 };
            let score = 6_000 + boundary_bonus - (start as i32 * 4) - len_penalty;
            if best_sub.is_none_or(|(best, _)| score > best) {
                best_sub = Some((score, start));
            }
        }
    }
    if let Some((score, start)) = best_sub {
        let byte_start = h_chars[start].1;
        let byte_end = h_chars[start + q_chars.len() - 1].2;
        return Some(Match {
            tier: 2,
            score,
            ranges: vec![(byte_start, byte_end)],
        });
    }

    // 4. Fuzzy subsequence match.
    // Find best-scoring subsequence starting from candidate positions of the first query char.
    let mut best_fuzzy: Option<(i32, Vec<usize>)> = None;
    let mut starts_checked = 0usize;
    for start in 0..h_chars.len() {
        if h_chars[start].0 != q_chars[0] {
            continue;
        }
        starts_checked += 1;
        if starts_checked > 16 {
            break;
        }
        let mut indices = Vec::with_capacity(q_chars.len());
        indices.push(start);
        let mut qi = 1usize;
        let mut hi = start + 1;
        while qi < q_chars.len() && hi < h_chars.len() {
            if h_chars[hi].0 == q_chars[qi] {
                indices.push(hi);
                qi += 1;
            }
            hi += 1;
        }
        if qi < q_chars.len() {
            if start == 0 {
                return None;
            }
            break;
        }
        let mut score = 2_000 - len_penalty - (start as i32 * 3);
        let mut prev_idx: Option<usize> = None;
        for &idx in &indices {
            if h_chars[idx].3 {
                score += 24;
            }
            if let Some(p) = prev_idx {
                if idx == p + 1 {
                    score += 18;
                } else {
                    score -= ((idx - p - 1) as i32).min(20) * 2;
                }
            }
            prev_idx = Some(idx);
        }
        let span = (indices[indices.len() - 1] - indices[0]) as i32;
        score -= span * 2;
        if best_fuzzy.as_ref().is_none_or(|(b, _)| score > *b) {
            best_fuzzy = Some((score, indices));
        }
    }
    let (score, indices) = best_fuzzy?;
    let spans: Vec<(usize, usize)> = indices
        .into_iter()
        .map(|i| (h_chars[i].1, h_chars[i].2))
        .collect();
    Some(Match {
        tier: 1,
        score,
        ranges: merge_ranges(&spans),
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SizeOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct SizeRule {
    pub op: SizeOp,
    pub bytes: u64,
}

impl SizeRule {
    fn matches(self, size: u64) -> bool {
        match self.op {
            SizeOp::Lt => size < self.bytes,
            SizeOp::Le => size <= self.bytes,
            SizeOp::Gt => size > self.bytes,
            SizeOp::Ge => size >= self.bytes,
            SizeOp::Eq => size == self.bytes,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DateRule {
    Today,
    Yesterday,
    Week,
    Month,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TypeRule {
    Kind(Kind),
    Folder,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum ChipKind {
    Ext(Vec<String>),
    Size(SizeRule),
    Date(DateRule),
    Type(TypeRule),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct FilterChip {
    pub raw: String,
    pub label: String,
    pub kind: ChipKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Exclusion {
    Ext,
    Size,
    Date,
    Type,
    Name,
}

#[derive(Clone, Default, Debug)]
pub(super) struct Query {
    pub text: String,
    pub chips: Vec<FilterChip>,
    pub day_start: i64,
    pub now: i64,
}

fn parse_size(spec: &str) -> Option<SizeRule> {
    let (op, rest) = if let Some(r) = spec.strip_prefix("<=") {
        (SizeOp::Le, r)
    } else if let Some(r) = spec.strip_prefix(">=") {
        (SizeOp::Ge, r)
    } else if let Some(r) = spec.strip_prefix('<') {
        (SizeOp::Lt, r)
    } else if let Some(r) = spec.strip_prefix('>') {
        (SizeOp::Gt, r)
    } else if let Some(r) = spec.strip_prefix('=') {
        (SizeOp::Eq, r)
    } else {
        (SizeOp::Le, spec)
    };
    let rest = rest.trim();
    let num_end = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.' || *b == b',')
        .count();
    if num_end == 0 {
        return None;
    }
    let num_str = rest[..num_end].replace(',', ".");
    let unit = rest[num_end..].trim().to_ascii_lowercase();
    let mult: f64 = match unit.as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1_000.0,
        "kib" => 1024.0,
        "m" | "mb" => 1_000_000.0,
        "mib" => 1024.0 * 1024.0,
        "g" | "gb" => 1_000_000_000.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(SizeRule {
        op,
        bytes: (value * mult).round() as u64,
    })
}

fn local_day_bounds() -> (i64, i64) {
    if let Ok(now) = glib::DateTime::now_local() {
        let now_unix = now.to_unix();
        let since_midnight =
            i64::from(now.hour()) * 3600 + i64::from(now.minute()) * 60 + i64::from(now.second());
        return (now_unix - since_midnight, now_unix);
    }
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    (now - (now % 86400), now)
}

impl Query {
    pub fn parse(input: &str) -> Self {
        let (day_start, now) = local_day_bounds();
        Self::parse_at(input, day_start, now)
    }

    pub fn parse_at(input: &str, day_start: i64, now: i64) -> Self {
        let mut text_parts = Vec::new();
        let mut chips = Vec::new();
        for token in input.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            if let Some(exts) = lower.strip_prefix("ext:") {
                let list: Vec<String> = exts
                    .split(',')
                    .map(|e| e.trim_start_matches('.').to_owned())
                    .filter(|e| !e.is_empty())
                    .collect();
                if !list.is_empty() {
                    chips.push(FilterChip {
                        raw: token.to_owned(),
                        label: format!("ext:{}", list.join(",")),
                        kind: ChipKind::Ext(list),
                    });
                    continue;
                }
            }
            if let Some(spec) = lower.strip_prefix("size:")
                && let Some(rule) = parse_size(spec)
            {
                chips.push(FilterChip {
                    raw: token.to_owned(),
                    label: token.to_owned(),
                    kind: ChipKind::Size(rule),
                });
                continue;
            }
            let date_rule = match lower.as_str() {
                "today" | "date:today" => Some((DateRule::Today, "today")),
                "yesterday" | "date:yesterday" => Some((DateRule::Yesterday, "yesterday")),
                "date:week" | "thisweek" => Some((DateRule::Week, "past 7 days")),
                "date:month" => Some((DateRule::Month, "past 30 days")),
                _ => None,
            };
            if let Some((rule, label)) = date_rule {
                chips.push(FilterChip {
                    raw: token.to_owned(),
                    label: label.to_owned(),
                    kind: ChipKind::Date(rule),
                });
                continue;
            }
            if let Some(kind_str) = lower.strip_prefix("type:") {
                let rule = match kind_str {
                    "image" | "images" | "img" => {
                        Some((TypeRule::Kind(Kind::Images), "type:image"))
                    }
                    "video" | "audio" | "recording" | "recordings" => {
                        Some((TypeRule::Kind(Kind::Recordings), "type:recording"))
                    }
                    "doc" | "docs" | "document" | "documents" => {
                        Some((TypeRule::Kind(Kind::Documents), "type:document"))
                    }
                    "archive" | "archives" | "zip" => {
                        Some((TypeRule::Kind(Kind::Archives), "type:archive"))
                    }
                    "folder" | "dir" | "directory" => Some((TypeRule::Folder, "type:folder")),
                    _ => None,
                };
                if let Some((rule, label)) = rule {
                    chips.push(FilterChip {
                        raw: token.to_owned(),
                        label: label.to_owned(),
                        kind: ChipKind::Type(rule),
                    });
                    continue;
                }
            }
            text_parts.push(token);
        }
        Self {
            text: text_parts.join(" "),
            chips,
            day_start,
            now,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.chips.is_empty()
    }

    pub fn check(
        &self,
        name: &str,
        is_dir: bool,
        size: u64,
        modified_secs: i64,
        mime: &str,
    ) -> Result<Option<Match>, Exclusion> {
        for chip in &self.chips {
            match &chip.kind {
                ChipKind::Ext(exts) => {
                    if is_dir {
                        return Err(Exclusion::Ext);
                    }
                    let ext = Path::new(name)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase);
                    if !ext.is_some_and(|e| exts.iter().any(|want| want == &e)) {
                        return Err(Exclusion::Ext);
                    }
                }
                ChipKind::Size(rule) => {
                    if is_dir || !rule.matches(size) {
                        return Err(Exclusion::Size);
                    }
                }
                ChipKind::Date(rule) => {
                    let ok = match rule {
                        DateRule::Today => modified_secs >= self.day_start,
                        DateRule::Yesterday => {
                            modified_secs >= self.day_start - 86400
                                && modified_secs < self.day_start
                        }
                        DateRule::Week => modified_secs >= self.now - 7 * 86400,
                        DateRule::Month => modified_secs >= self.now - 30 * 86400,
                    };
                    if !ok {
                        return Err(Exclusion::Date);
                    }
                }
                ChipKind::Type(rule) => match rule {
                    TypeRule::Folder if !is_dir => return Err(Exclusion::Type),
                    TypeRule::Kind(k) if is_dir || !k.matches(mime) => {
                        return Err(Exclusion::Type);
                    }
                    _ => {}
                },
            }
        }
        if self.text.is_empty() {
            Ok(None)
        } else {
            fuzzy_match(name, &self.text)
                .map(Some)
                .ok_or(Exclusion::Name)
        }
    }

    pub fn check_info(&self, info: &gio::FileInfo) -> Result<Option<Match>, Exclusion> {
        let name = info.display_name();
        let is_dir = info.file_type() == gio::FileType::Directory;
        let size = info.size().max(0) as u64;
        let modified = info.attribute_uint64("time::modified") as i64;
        let mime = info.content_type().unwrap_or_default();
        self.check(&name, is_dir, size, modified, &mime)
    }
}

pub(super) fn remove_token(input: &str, raw_token: &str) -> String {
    let mut removed = false;
    let kept: Vec<&str> = input
        .split_whitespace()
        .filter(|&t| {
            if !removed && t == raw_token {
                removed = true;
                false
            } else {
                true
            }
        })
        .collect();
    kept.join(" ")
}

pub(super) fn apply_highlight(label: &gtk::Label, name: &str, needle: &str) {
    if needle.is_empty() {
        label.set_attributes(None);
        return;
    }
    let Some(m) = fuzzy_match(name, needle) else {
        label.set_attributes(None);
        return;
    };
    let attrs = gtk::pango::AttrList::new();
    for (start, end) in m.ranges {
        let mut weight = gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold);
        weight.set_start_index(start as u32);
        weight.set_end_index(end as u32);
        attrs.insert(weight);
        let mut under = gtk::pango::AttrInt::new_underline(gtk::pango::Underline::Single);
        under.set_start_index(start as u32);
        under.set_end_index(end as u32);
        attrs.insert(under);
    }
    label.set_attributes(Some(&attrs));
}

fn is_network_fstype(fstype: &str) -> bool {
    matches!(
        fstype,
        "nfs"
            | "nfs4"
            | "cifs"
            | "smb3"
            | "smbfs"
            | "ncpfs"
            | "afs"
            | "ceph"
            | "9p"
            | "davfs"
            | "fuse.sshfs"
            | "fuse.gvfsd-fuse"
            | "fuse.rclone"
            | "fuse.s3fs"
            | "fuse.curlftpfs"
    )
}

fn is_network_magic(magic: i64) -> bool {
    matches!(
        magic as u64,
        0x6969 // NFS_SUPER_MAGIC
            | 0x517b // SMB_SUPER_MAGIC
            | 0xfe53_4d42 // SMB2_SUPER_MAGIC
            | 0xff53_4d42 // CIFS_SUPER_MAGIC
            | 0x564c // NCP_SUPER_MAGIC
            | 0x5346_414f // AFS_SUPER_MAGIC
            | 0x00c3_6400 // CEPH_SUPER_MAGIC
            | 0x0102_1997 // V9FS_MAGIC
    )
}

fn parse_network_mounts(mountinfo: &str) -> HashSet<PathBuf> {
    let mut mounts = HashSet::new();
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let mut left_cols = left.split(' ');
        let Some(mount_point) = left_cols.nth(4) else {
            continue;
        };
        let Some(fstype) = right.split(' ').next() else {
            continue;
        };
        if is_network_fstype(fstype) {
            let unescaped = mount_point
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\134", "\\");
            mounts.insert(PathBuf::from(unescaped));
        }
    }
    mounts
}

fn is_network_mount(path: &Path, known_network: &HashSet<PathBuf>) -> bool {
    if known_network.contains(path) {
        return true;
    }
    rustix::fs::statfs(path).is_ok_and(|st| is_network_magic(st.f_type))
}

#[derive(Debug)]
pub(super) struct WalkEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub size: u64,
    pub modified: u64,
    pub mime: String,
}

impl WalkEntry {
    pub fn to_file_info(&self) -> gio::FileInfo {
        let info = gio::FileInfo::new();
        info.set_name(&self.name);
        info.set_display_name(&self.name);
        info.set_file_type(if self.is_dir {
            gio::FileType::Directory
        } else {
            gio::FileType::Regular
        });
        info.set_is_hidden(self.is_hidden);
        info.set_size(self.size as i64);
        info.set_attribute_uint64("time::modified", self.modified);
        info.set_content_type(&self.mime);
        info.set_attribute_object("standard::file", &gio::File::for_path(&self.path));
        info
    }
}

pub(super) enum WalkEvent {
    Batch(Vec<WalkEntry>),
    Done { skipped_network: bool, capped: bool },
}

pub(super) fn walk_subfolders(
    root: &Path,
    query: &Query,
    hidden: bool,
    cancelled: &AtomicBool,
    tx: &mpsc::Sender<WalkEvent>,
) {
    let Ok(root_meta) = std::fs::metadata(root) else {
        let _ = tx.send(WalkEvent::Done {
            skipped_network: false,
            capped: false,
        });
        return;
    };
    let root_dev = root_meta.dev();
    let known_network = std::fs::read_to_string("/proc/self/mountinfo")
        .map(|s| parse_network_mounts(&s))
        .unwrap_or_default();

    let mut visited = HashSet::new();
    visited.insert((root_meta.dev(), root_meta.ino()));
    let mut queue = VecDeque::new();
    queue.push_back(root.to_owned());

    let mut batch = Vec::with_capacity(32);
    let mut sent = 0usize;
    let mut skipped_network = false;
    let mut capped = false;

    while let Some(dir) = queue.pop_front() {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let raw_name = entry.file_name();
            let name = raw_name.to_string_lossy().into_owned();
            let is_hidden = name.starts_with('.');
            if !hidden && is_hidden {
                continue;
            }
            let path = entry.path();
            let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let meta = if sym_meta.file_type().is_symlink() {
                match std::fs::metadata(&path) {
                    Ok(m) => m,
                    Err(_) => continue,
                }
            } else {
                sym_meta
            };

            let is_dir = meta.is_dir();
            if is_dir {
                // Avoid crossing into network mounts unless the user started inside one.
                if meta.dev() != root_dev && is_network_mount(&path, &known_network) {
                    skipped_network = true;
                    continue;
                }
                if visited.insert((meta.dev(), meta.ino())) {
                    queue.push_back(path.clone());
                }
            } else if !meta.is_file() {
                continue;
            }

            let size = if is_dir { 0 } else { meta.len() };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let mime = if is_dir {
                "inode/directory".to_owned()
            } else {
                gio::content_type_guess(Some(&name), None).0.to_string()
            };

            if query
                .check(&name, is_dir, size, modified as i64, &mime)
                .is_ok()
            {
                batch.push(WalkEntry {
                    path,
                    name,
                    is_dir,
                    is_hidden,
                    size,
                    modified,
                    mime,
                });
                sent += 1;
                if batch.len() >= 32
                    && tx
                        .send(WalkEvent::Batch(std::mem::take(&mut batch)))
                        .is_err()
                {
                    return;
                }
                if sent >= MAX_SUBFOLDER_RESULTS {
                    capped = true;
                    break;
                }
            }
        }
        if capped {
            break;
        }
    }
    if !batch.is_empty() {
        let _ = tx.send(WalkEvent::Batch(batch));
    }
    let _ = tx.send(WalkEvent::Done {
        skipped_network,
        capped,
    });
}

pub(super) struct SubfolderSearch {
    pub active: std::cell::Cell<bool>,
    pub scanning: std::cell::Cell<bool>,
    pub skipped_network: std::cell::Cell<bool>,
    pub capped: std::cell::Cell<bool>,
    pub store: gio::ListStore,
    pub cancel: std::cell::RefCell<Option<Arc<AtomicBool>>>,
    pub timer: std::cell::RefCell<Option<glib::SourceId>>,
    pub root: std::cell::RefCell<Option<PathBuf>>,
}

impl SubfolderSearch {
    pub fn new() -> Self {
        Self {
            active: std::cell::Cell::new(false),
            scanning: std::cell::Cell::new(false),
            skipped_network: std::cell::Cell::new(false),
            capped: std::cell::Cell::new(false),
            store: gio::ListStore::new::<gio::FileInfo>(),
            cancel: Default::default(),
            timer: Default::default(),
            root: Default::default(),
        }
    }

    pub fn stop_worker(&self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(id) = self.timer.take()
            && glib::MainContext::default()
                .find_source_by_id(&id)
                .is_some()
        {
            id.remove();
        }
        self.scanning.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn fuzzy_ranks_exact_then_prefix_then_substring_then_subsequence() {
        let exact = fuzzy_match("report.pdf", "report").unwrap();
        let prefix = fuzzy_match("report-2026.pdf", "report").unwrap();
        let sub = fuzzy_match("annual-report.pdf", "report").unwrap();
        let fuzzy = fuzzy_match("r_e_p_o_r_t.pdf", "report").unwrap();
        assert!(exact.tier > prefix.tier);
        assert!(prefix.tier > sub.tier);
        assert!(sub.tier > fuzzy.tier);
        assert_eq!(exact.ranges, vec![(0, 6)]);
        assert_eq!(prefix.ranges, vec![(0, 6)]);
        assert_eq!(sub.ranges, vec![(7, 13)]);
        assert!(!fuzzy.ranges.is_empty());
        assert!(fuzzy_match("notes.txt", "xyz").is_none());

        // Multi-byte UTF-8 ranges must remain valid slice boundaries.
        let uni = fuzzy_match("Käyttöohje.txt", "käy").unwrap();
        for (s, e) in uni.ranges {
            assert!("Käyttöohje.txt".is_char_boundary(s));
            assert!("Käyttöohje.txt".is_char_boundary(e));
        }
    }

    #[test]
    fn structured_query_parses_ext_size_date_and_removes_tokens() {
        let day_start = 1_700_000_000;
        let now = day_start + 3600;
        let q = Query::parse_at("holiday ext:png,jpg size:<10MB today", day_start, now);
        assert_eq!(q.text, "holiday");
        assert_eq!(q.chips.len(), 3);
        assert!(
            q.check(
                "holiday-1.png",
                false,
                5_000_000,
                day_start + 100,
                "image/png"
            )
            .is_ok()
        );
        assert_eq!(
            q.check(
                "holiday-1.pdf",
                false,
                5_000_000,
                day_start + 100,
                "application/pdf"
            ),
            Err(Exclusion::Ext)
        );
        assert_eq!(
            q.check(
                "holiday-1.png",
                false,
                15_000_000,
                day_start + 100,
                "image/png"
            ),
            Err(Exclusion::Size)
        );
        assert_eq!(
            q.check("holiday-1.png", false, 1_000, day_start - 10, "image/png"),
            Err(Exclusion::Date)
        );
        assert_eq!(
            remove_token("holiday ext:png size:<10MB today", "size:<10MB"),
            "holiday ext:png today"
        );
    }

    #[test]
    fn mountinfo_detects_network_filesystems() {
        let sample = "\
22 1 0:21 / / rw,relatime - ext4 /dev/nvme0n1p2 rw
55 22 0:44 / /mnt/My\\040NAS rw,relatime - cifs //nas/share rw
56 22 0:45 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
57 22 0:46 / /mnt/usb rw - exfat /dev/sda1 rw
";
        let net = parse_network_mounts(sample);
        assert!(net.contains(Path::new("/mnt/My NAS")));
        assert!(net.contains(Path::new("/run/user/1000/gvfs")));
        assert!(!net.contains(Path::new("/")));
        assert!(!net.contains(Path::new("/mnt/usb")));
    }

    #[test]
    fn subfolder_walker_streams_results_skips_symlink_loops_and_cancels() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("deep-shot.png"), b"png").unwrap();
        std::fs::write(nested.join("notes.txt"), b"txt").unwrap();
        // Circular symlink back to root must not loop forever.
        symlink(root.path(), nested.join("loop")).unwrap();

        let q = Query::parse("shot ext:png");
        let cancel = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        walk_subfolders(root.path(), &q, false, &cancel, &tx);
        drop(tx);

        let mut found = Vec::new();
        for ev in rx {
            if let WalkEvent::Batch(items) = ev {
                found.extend(items.into_iter().map(|i| i.name));
            }
        }
        assert_eq!(found, vec!["deep-shot.png"]);

        // Pre-cancelled walk exits immediately with zero results.
        let cancelled = AtomicBool::new(true);
        let (tx2, rx2) = mpsc::channel();
        walk_subfolders(root.path(), &q, false, &cancelled, &tx2);
        assert!(rx2.try_iter().next().is_none());
    }
}

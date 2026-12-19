//! Navigation set model (FR-3): selected-folder identity, sorted local media,
//! logical Viewer destination, and mutation outcomes. Pure logic — no GTK or
//! GIO types — so the future Explorer can reuse it (NFR-6.1). The window
//! adapter translates filesystem monitor events into these transitions.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::SystemTime;

use crate::config::{Sort, SortOrder, is_supported};

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    /// Only meaningful under `SortOrder::Date`; reading it costs a stat
    /// per file, so name sorting leaves it at the epoch rather than pay
    /// for a value nothing compares (see `mtime_of`).
    mtime: SystemTime,
}

#[derive(Debug)]
pub(crate) struct Folder {
    directory: PathBuf,
    entries: Vec<Entry>,
    sort: Sort,
}

/// One selected folder and the logical Viewer destination within it.
///
/// GTK and GIO feed changes into this model, but presentation and monitoring
/// stay in `window` (NFR-6.1). A generation belongs to each destination so
/// asynchronous media work can prove that it still targets the active item.
#[derive(Debug, Default)]
pub(crate) struct Navigation {
    folder: Option<Folder>,
    current: Option<usize>,
    set_generation: u64,
    generation: u64,
}

/// Identity of one installed Navigation set. Reopening the same directory
/// creates a new identity so late monitor and file-operation results cannot
/// target the replacement session by path alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NavigationSetId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Destination {
    pub index: usize,
    pub path: PathBuf,
    pub generation: u64,
}

/// Filesystem facts gathered by the asynchronous window adapter. The model
/// accepts only supported regular-file snapshots into the Navigation set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileSnapshot {
    path: PathBuf,
    modified: SystemTime,
    kind: SnapshotKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotKind {
    Regular,
    Other,
}

impl FileSnapshot {
    pub(crate) fn new(path: PathBuf, modified: SystemTime, kind: SnapshotKind) -> Self {
        Self {
            path,
            modified,
            kind,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemovalOutcome {
    NotFound,
    CurrentPreserved,
    CurrentRemoved(Option<Destination>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RenameOutcome {
    Preserved,
    Renamed(Destination),
    Removed(Option<Destination>),
}

/// The outcome of scanning a target path that may be a directory or file.
#[derive(Debug)]
pub(crate) enum TargetOutcome {
    Cancelled,
    NoParent {
        path: PathBuf,
    },
    Folder {
        dir: PathBuf,
        folder: Folder,
    },
    File {
        path: PathBuf,
        folder: Folder,
    },
    Error {
        path: PathBuf,
        error: std::io::Error,
    },
}

impl Folder {
    /// Scan `dir` for supported media. Unreadable entries are skipped.
    #[cfg(test)]
    pub(crate) fn scan(dir: &Path, sort: Sort) -> std::io::Result<Folder> {
        Self::scan_cancellable(dir, sort, &AtomicBool::new(false))
    }

    /// Scan `dir` for supported media with cancellation support.
    pub(crate) fn scan_cancellable(
        dir: &Path,
        sort: Sort,
        cancelled: &AtomicBool,
    ) -> std::io::Result<Folder> {
        if cancelled.load(AtomicOrdering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "folder scan cancelled",
            ));
        }
        let mut entries = Vec::new();
        for result in std::fs::read_dir(dir)? {
            if cancelled.load(AtomicOrdering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "folder scan cancelled",
                ));
            }
            let Ok(dir_entry) = result else { continue };
            let file_name = dir_entry.file_name();
            // Extension first: it is pure string work on OsStr, and it rejects most
            // of a mixed directory before anything touches the filesystem or allocates.
            if !is_supported(Path::new(&file_name)) {
                continue;
            }
            let path = dir_entry.path();
            if !is_regular_file(&dir_entry, &path) {
                continue;
            }
            entries.push(Entry {
                mtime: mtime_of(&dir_entry, sort),
                path,
            });
        }
        if cancelled.load(AtomicOrdering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "folder scan cancelled",
            ));
        }
        let mut folder = Folder {
            directory: dir.to_path_buf(),
            entries,
            sort,
        };
        folder
            .entries
            .sort_by(|left, right| folder_cmp(left, right, sort));
        Ok(folder)
    }

    /// Scan a target path that could be a folder or a media file.
    pub(crate) fn scan_target(
        requested: &Path,
        sort: Sort,
        cancelled: &AtomicBool,
    ) -> TargetOutcome {
        if cancelled.load(AtomicOrdering::Relaxed) {
            return TargetOutcome::Cancelled;
        }
        let path = requested
            .canonicalize()
            .unwrap_or_else(|_| requested.to_path_buf());
        if path.is_dir() {
            match Self::scan_cancellable(&path, sort, cancelled) {
                Ok(folder) => TargetOutcome::Folder { dir: path, folder },
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => TargetOutcome::Cancelled,
                Err(error) => TargetOutcome::Error { path, error },
            }
        } else {
            let Some(dir) = path.parent().map(Path::to_path_buf) else {
                return TargetOutcome::NoParent { path };
            };
            match Self::scan_cancellable(&dir, sort, cancelled) {
                Ok(folder) => TargetOutcome::File { path, folder },
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => TargetOutcome::Cancelled,
                Err(error) => TargetOutcome::Error { path, error },
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get(&self, index: usize) -> Option<&Path> {
        self.entries.get(index).map(|entry| entry.path.as_path())
    }

    fn index_of(&self, path: &Path) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path == path)
    }

    /// Index to show after `index`, honoring `wrap` (FR-3.3).
    fn next(&self, index: usize, wrap: bool) -> Option<usize> {
        if index + 1 < self.entries.len() {
            Some(index + 1)
        } else if wrap && !self.entries.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    fn prev(&self, index: usize, wrap: bool) -> Option<usize> {
        if index > 0 {
            Some(index - 1)
        } else if wrap && !self.entries.is_empty() {
            Some(self.entries.len() - 1)
        } else {
            None
        }
    }

    /// Insert a newly appeared file at its sorted position (FR-3.5).
    /// Returns its index, or None if unsupported or already present
    /// (guards against monitor/undo double-insertion).
    fn insert(&mut self, snapshot: FileSnapshot) -> Option<usize> {
        if snapshot.path.parent() != Some(self.directory.as_path())
            || !is_supported(&snapshot.path)
            || snapshot.kind != SnapshotKind::Regular
            || self.index_of(&snapshot.path).is_some()
        {
            return None;
        }
        let mtime = match self.sort.order {
            SortOrder::Date => snapshot.modified,
            SortOrder::Name => SystemTime::UNIX_EPOCH,
        };
        let entry = Entry {
            path: snapshot.path,
            mtime,
        };
        let sort = self.sort;
        let index = self
            .entries
            .partition_point(|candidate| folder_cmp(candidate, &entry, sort) == Ordering::Less);
        self.entries.insert(index, entry);
        Some(index)
    }

    /// Remove a vanished file. Returns its former index.
    fn remove(&mut self, path: &Path) -> Option<usize> {
        let index = self.index_of(path)?;
        self.entries.remove(index);
        Some(index)
    }
}

impl Navigation {
    pub(crate) fn install(&mut self, folder: Folder) {
        self.folder = Some(folder);
        self.current = None;
        self.set_generation = self.set_generation.wrapping_add(1);
        self.bump_generation();
    }

    pub(crate) fn set_id(&self) -> Option<NavigationSetId> {
        self.folder
            .as_ref()
            .map(|_| NavigationSetId(self.set_generation))
    }

    pub(crate) fn directory(&self) -> Option<&Path> {
        self.folder
            .as_ref()
            .map(|folder| folder.directory.as_path())
    }

    pub(crate) fn len(&self) -> usize {
        self.folder.as_ref().map_or(0, Folder::len)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Path> {
        self.folder.as_ref()?.get(index)
    }

    pub(crate) fn index_of(&self, path: &Path) -> Option<usize> {
        self.folder.as_ref()?.index_of(path)
    }

    pub(crate) fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub(crate) fn current_path(&self) -> Option<&Path> {
        self.get(self.current?)
    }

    pub(crate) fn current_destination(&self) -> Option<Destination> {
        self.destination()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn is_current_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub(crate) fn select(&mut self, index: usize) -> Option<Destination> {
        self.get(index)?;
        self.current = Some(index);
        self.bump_generation();
        self.destination()
    }

    pub(crate) fn clear_current(&mut self) {
        self.current = None;
        self.bump_generation();
    }

    /// Invalidate work for the current destination without losing its
    /// logical position, as when its decode resolves to an error state.
    pub(crate) fn supersede(&mut self) {
        self.bump_generation();
    }

    pub(crate) fn next(&self, wrap: bool) -> Option<usize> {
        let folder = self.folder.as_ref()?;
        match self.current {
            Some(index) => folder.next(index, wrap),
            None if !folder.is_empty() => Some(0),
            None => None,
        }
    }

    pub(crate) fn prev(&self, wrap: bool) -> Option<usize> {
        let folder = self.folder.as_ref()?;
        match self.current {
            Some(index) => folder.prev(index, wrap),
            None if !folder.is_empty() => Some(folder.len() - 1),
            None => None,
        }
    }

    pub(crate) fn next_from(&self, index: usize, wrap: bool) -> Option<usize> {
        self.folder.as_ref()?.next(index, wrap)
    }

    pub(crate) fn prev_from(&self, index: usize, wrap: bool) -> Option<usize> {
        self.folder.as_ref()?.prev(index, wrap)
    }

    pub(crate) fn insert(&mut self, snapshot: FileSnapshot) -> Option<usize> {
        self.insert_entry(snapshot)
    }

    pub(crate) fn remove(&mut self, path: &Path) -> RemovalOutcome {
        let was_current = self.current_path() == Some(path);
        let Some(index) = self.remove_entry(path) else {
            return RemovalOutcome::NotFound;
        };
        if was_current {
            self.current = (!self.is_empty()).then(|| index.min(self.len() - 1));
            self.bump_generation();
            RemovalOutcome::CurrentRemoved(self.destination())
        } else {
            RemovalOutcome::CurrentPreserved
        }
    }

    /// Record the monitor's move immediately so subsequent events address the
    /// new logical path. Existing metadata is provisional until the adapter
    /// validates the destination; this does not read from the filesystem.
    pub(crate) fn rename_pending(&mut self, old: &Path, new: &Path) -> RenameOutcome {
        let snapshot = self.folder.as_ref().and_then(|folder| {
            let index = folder.index_of(old).or_else(|| folder.index_of(new))?;
            Some(FileSnapshot::new(
                new.to_path_buf(),
                folder.entries[index].mtime,
                SnapshotKind::Regular,
            ))
        });
        self.rename(old, new, snapshot)
    }

    pub(crate) fn rename(
        &mut self,
        old: &Path,
        new: &Path,
        snapshot: Option<FileSnapshot>,
    ) -> RenameOutcome {
        let current_affected = self
            .current_path()
            .is_some_and(|current| current == old || current == new);

        self.remove_entry(old);
        if new != old {
            // A replace-style rename can overwrite an existing destination.
            // Remove that stale entry so insertion refreshes its metadata and
            // leaves exactly one copy of the destination path.
            self.remove_entry(new);
        }
        let inserted = snapshot.and_then(|snapshot| self.insert_entry(snapshot));

        if current_affected {
            if let Some(index) = inserted {
                self.current = Some(index);
                self.bump_generation();
                self.destination()
                    .map_or(RenameOutcome::Preserved, RenameOutcome::Renamed)
            } else {
                self.current = self
                    .current
                    .filter(|_| !self.is_empty())
                    .map(|index| index.min(self.len() - 1));
                self.bump_generation();
                RenameOutcome::Removed(self.destination())
            }
        } else {
            RenameOutcome::Preserved
        }
    }

    fn insert_entry(&mut self, snapshot: FileSnapshot) -> Option<usize> {
        let index = self.folder.as_mut()?.insert(snapshot)?;
        if self.current.is_some_and(|current| index <= current) {
            self.current = self.current.map(|current| current + 1);
        }
        Some(index)
    }

    fn remove_entry(&mut self, path: &Path) -> Option<usize> {
        let index = self.folder.as_mut()?.remove(path)?;
        if self.current.is_some_and(|current| index < current) {
            self.current = self.current.map(|current| current - 1);
        }
        Some(index)
    }

    fn destination(&self) -> Option<Destination> {
        let index = self.current?;
        Some(Destination {
            index,
            path: self.get(index)?.to_path_buf(),
            generation: self.generation,
        })
    }

    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Whether a directory entry is a regular file. `DirEntry::file_type`
/// comes from readdir's `d_type` on Linux, so it usually costs no syscall
/// at all — but it describes the *link*, so a symlink has to be followed
/// the slow way or symlinked images would vanish from the folder.
fn is_regular_file(dir_entry: &std::fs::DirEntry, path: &Path) -> bool {
    match dir_entry.file_type() {
        Ok(file_type) if file_type.is_symlink() => path.is_file(),
        Ok(file_type) => file_type.is_file(),
        Err(_) => path.is_file(),
    }
}

/// Modification time, read only when something will actually order by it
/// — it is a second stat per file, and name sorting never looks at it.
fn mtime_of(dir_entry: &std::fs::DirEntry, sort: Sort) -> SystemTime {
    match sort.order {
        SortOrder::Date => dir_entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH),
        SortOrder::Name => SystemTime::UNIX_EPOCH,
    }
}

fn folder_cmp(left: &Entry, right: &Entry, sort: Sort) -> Ordering {
    let ordering = folder_cmp_forward(left, right, sort.order);
    if sort.reverse {
        ordering.reverse()
    } else {
        ordering
    }
}

fn folder_cmp_forward(left: &Entry, right: &Entry, order: SortOrder) -> Ordering {
    let compare_names = || {
        natural_cmp(
            &left.path.file_name().unwrap_or_default().to_string_lossy(),
            &right.path.file_name().unwrap_or_default().to_string_lossy(),
        )
    };
    match order {
        SortOrder::Name => compare_names(),
        // Newest first (FR-3.2); name breaks ties for a stable order.
        SortOrder::Date => right.mtime.cmp(&left.mtime).then_with(compare_names),
    }
}

/// Case-insensitive natural ordering: `img2` < `img10` (FR-3.2).
pub(crate) fn natural_cmp(left: &str, right: &str) -> Ordering {
    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    let mut left_index = 0;
    let mut right_index = 0;

    // Fast path for ASCII filenames avoids UTF-8 decoding and Unicode case tables.
    loop {
        match (left_bytes.get(left_index), right_bytes.get(right_index)) {
            (None, None) => return left.cmp(right), // full tie-break for stability
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&left_byte), Some(&right_byte)) => {
                if !left_byte.is_ascii() || !right_byte.is_ascii() {
                    return natural_cmp_unicode(
                        left,
                        right,
                        &left[left_index..],
                        &right[right_index..],
                    );
                }
                if left_byte.is_ascii_digit() && right_byte.is_ascii_digit() {
                    let left_number = take_ascii_number(left_bytes, &mut left_index);
                    let right_number = take_ascii_number(right_bytes, &mut right_index);
                    match left_number.cmp(&right_number) {
                        Ordering::Equal => continue,
                        ordering => return ordering,
                    }
                }
                match left_byte
                    .to_ascii_lowercase()
                    .cmp(&right_byte.to_ascii_lowercase())
                {
                    Ordering::Equal => {
                        left_index += 1;
                        right_index += 1;
                    }
                    ordering => return ordering,
                }
            }
        }
    }
}

fn natural_cmp_unicode(full_left: &str, full_right: &str, left: &str, right: &str) -> Ordering {
    let mut left_chars = left.chars().peekable();
    let mut right_chars = right.chars().peekable();
    loop {
        match (left_chars.peek().copied(), right_chars.peek().copied()) {
            (None, None) => return full_left.cmp(full_right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(left_char), Some(right_char)) => {
                if left_char.is_ascii_digit() && right_char.is_ascii_digit() {
                    let left_number = take_number(&mut left_chars);
                    let right_number = take_number(&mut right_chars);
                    match left_number.cmp(&right_number) {
                        Ordering::Equal => {}
                        ordering => return ordering,
                    }
                } else {
                    let left_lower = left_char.to_lowercase().next().unwrap_or(left_char);
                    let right_lower = right_char.to_lowercase().next().unwrap_or(right_char);
                    match left_lower.cmp(&right_lower) {
                        Ordering::Equal => {
                            left_chars.next();
                            right_chars.next();
                        }
                        ordering => return ordering,
                    }
                }
            }
        }
    }
}

/// Consume a run of ASCII digits as a number; leading zeros don't change value.
fn take_ascii_number(bytes: &[u8], index: &mut usize) -> u128 {
    let mut number: u128 = 0;
    while let Some(&byte) = bytes.get(*index) {
        if !byte.is_ascii_digit() {
            break;
        }
        number = number
            .saturating_mul(10)
            .saturating_add(u128::from(byte - b'0'));
        *index += 1;
    }
    number
}

/// Consume a run of digits as a number; leading zeros don't change value.
fn take_number(chars: &mut std::iter::Peekable<std::str::Chars>) -> u128 {
    let mut number: u128 = 0;
    while let Some(ch) = chars.peek().copied() {
        if let Some(digit) = ch.to_digit(10) {
            number = number.saturating_mul(10).saturating_add(u128::from(digit));
            chars.next();
        } else {
            break;
        }
    }
    number
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    fn by_name() -> Sort {
        Sort {
            order: SortOrder::Name,
            reverse: false,
        }
    }

    fn names(f: &Folder) -> Vec<String> {
        (0..f.len())
            .map(|i| {
                f.get(i)
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    fn snapshot(path: &Path) -> FileSnapshot {
        let modified = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        FileSnapshot::new(path.to_path_buf(), modified, SnapshotKind::Regular)
    }

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("open-mpv-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn natural_ordering() {
        assert_eq!(natural_cmp("img2.jpg", "img10.jpg"), Ordering::Less);
        assert_eq!(natural_cmp("img10.jpg", "img2.jpg"), Ordering::Greater);
        assert_eq!(natural_cmp("a.png", "B.png"), Ordering::Less); // case-insensitive
        assert_eq!(
            natural_cmp("img007.jpg", "img7.jpg"),
            natural_cmp("img007.jpg", "img7.jpg")
        ); // stable
        assert_eq!(natural_cmp("x.jpg", "x.jpg"), Ordering::Equal);
        assert_eq!(natural_cmp("9.jpg", "10.jpg"), Ordering::Less);
    }

    #[test]
    fn scan_sorts_and_filters() {
        let dir = tempdir("scan");
        for name in ["b10.jpg", "b2.jpg", "a.png", "notes.txt", "z.gif"] {
            File::create(dir.join(name)).unwrap();
        }
        let folder = Folder::scan(&dir, by_name()).unwrap();
        let names: Vec<_> = (0..folder.len())
            .map(|i| {
                folder
                    .get(i)
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(names, ["a.png", "b2.jpg", "b10.jpg", "z.gif"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_target_handles_file_folder_and_cancellation() {
        let dir = tempdir("scan-target");
        let file = dir.join("image.png");
        File::create(&file).unwrap();

        let cancelled = AtomicBool::new(true);
        let res_cancel = Folder::scan_target(&dir, by_name(), &cancelled);
        assert!(matches!(res_cancel, TargetOutcome::Cancelled));

        let not_cancelled = AtomicBool::new(false);
        let res_dir = Folder::scan_target(&dir, by_name(), &not_cancelled);
        assert!(matches!(res_dir, TargetOutcome::Folder { ref folder, .. } if folder.len() == 1));

        let res_file = Folder::scan_target(&file, by_name(), &not_cancelled);
        assert!(matches!(res_file, TargetOutcome::File { ref folder, .. } if folder.len() == 1));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_cancellable_stops_on_flag() {
        let dir = tempdir("cancel-scan");
        for i in 0..10 {
            File::create(dir.join(format!("{i}.jpg"))).unwrap();
        }
        let cancelled = AtomicBool::new(true);
        let err = Folder::scan_cancellable(&dir, by_name(), &cancelled).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_large_mixed_directory() {
        let dir = tempdir("large-dir-perf");
        // Create 2000 non-supported files and 5 supported images
        for i in 0..2000 {
            File::create(dir.join(format!("{i}.tmp"))).unwrap();
        }
        for i in 0..5 {
            File::create(dir.join(format!("img_{i}.jpg"))).unwrap();
        }
        let folder = Folder::scan(&dir, by_name()).unwrap();
        assert_eq!(folder.len(), 5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_skips_unsupported_entries_cheaply() {
        let dir = tempdir("cheap-filter");
        for i in 0..100 {
            File::create(dir.join(format!("{i}.txt"))).unwrap();
            File::create(dir.join(format!("{i}.log"))).unwrap();
        }
        File::create(dir.join("photo.jpg")).unwrap();
        let folder = Folder::scan(&dir, by_name()).unwrap();
        assert_eq!(folder.len(), 1);
        assert_eq!(names(&folder), ["photo.jpg"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The scan reads `d_type` from readdir rather than stat-ing every
    /// entry, but `d_type` describes the link, not its target — a symlink
    /// has to be followed or symlinked images disappear from the folder.
    #[test]
    fn symlinked_images_are_found_and_broken_links_are_not() {
        let dir = tempdir("symlink");
        File::create(dir.join("real.jpg")).unwrap();
        std::os::unix::fs::symlink(dir.join("real.jpg"), dir.join("link.jpg")).unwrap();
        std::os::unix::fs::symlink(dir.join("gone.jpg"), dir.join("broken.jpg")).unwrap();

        let folder = Folder::scan(&dir, by_name()).unwrap();
        assert_eq!(
            names(&folder),
            ["link.jpg", "real.jpg"],
            "a symlink to an image counts; a dangling one does not"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Guards the stat that name sorting skips: date sorting still has to
    /// read real modification times.
    #[test]
    fn date_sort_orders_by_modification_time() {
        let dir = tempdir("date");
        for name in ["oldest.jpg", "middle.jpg", "newest.jpg"] {
            File::create(dir.join(name)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let by_date = |reverse| Sort {
            order: SortOrder::Date,
            reverse,
        };
        // Newest first is the default direction for dates (FR-3.2).
        let folder = Folder::scan(&dir, by_date(false)).unwrap();
        assert_eq!(names(&folder), ["newest.jpg", "middle.jpg", "oldest.jpg"]);
        let folder = Folder::scan(&dir, by_date(true)).unwrap();
        assert_eq!(names(&folder), ["oldest.jpg", "middle.jpg", "newest.jpg"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reverse_flips_the_order_and_insertion_follows_it() {
        let dir = tempdir("reverse");
        for name in ["a.jpg", "b2.jpg", "b10.jpg"] {
            File::create(dir.join(name)).unwrap();
        }
        let sort = Sort {
            order: SortOrder::Name,
            reverse: true,
        };
        let mut folder = Folder::scan(&dir, sort).unwrap();
        // Natural order reversed: b10 before b2, not lexical.
        assert_eq!(names(&folder), ["b10.jpg", "b2.jpg", "a.jpg"]);
        // A file appearing later lands in the reversed position too.
        let c = dir.join("c.jpg");
        File::create(&c).unwrap();
        assert_eq!(folder.insert(snapshot(&c)), Some(0));
        assert_eq!(names(&folder), ["c.jpg", "b10.jpg", "b2.jpg", "a.jpg"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn navigation_and_wrap() {
        let dir = tempdir("nav");
        for name in ["1.jpg", "2.jpg", "3.jpg"] {
            File::create(dir.join(name)).unwrap();
        }
        let folder = Folder::scan(&dir, by_name()).unwrap();
        assert_eq!(folder.next(0, false), Some(1));
        assert_eq!(folder.next(2, false), None); // no wrap at end (FR-3.3)
        assert_eq!(folder.next(2, true), Some(0));
        assert_eq!(folder.prev(0, false), None);
        assert_eq!(folder.prev(0, true), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn insert_remove_and_dedup() {
        let dir = tempdir("mut");
        for name in ["a.jpg", "c.jpg"] {
            File::create(dir.join(name)).unwrap();
        }
        let mut folder = Folder::scan(&dir, by_name()).unwrap();
        let b = dir.join("b.jpg");
        File::create(&b).unwrap();
        assert_eq!(folder.insert(snapshot(&b)), Some(1)); // sorted position
        assert_eq!(folder.insert(snapshot(&b)), None); // double-insertion guarded
        assert_eq!(
            folder.insert(FileSnapshot::new(
                dir.join("x.txt"),
                SystemTime::UNIX_EPOCH,
                SnapshotKind::Regular,
            )),
            None
        ); // unsupported
        assert_eq!(folder.remove(&b), Some(1));
        assert_eq!(folder.remove(&b), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn insertion_stays_within_the_selected_folder() {
        let dir = tempdir("insert-scope");
        let other = tempdir("insert-scope-other");
        File::create(dir.join("a.jpg")).unwrap();
        File::create(other.join("b.jpg")).unwrap();
        let mut folder = Folder::scan(&dir, by_name()).unwrap();

        assert_eq!(folder.insert(snapshot(&other.join("b.jpg"))), None);
        assert_eq!(names(&folder), ["a.jpg"]);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn insertion_rejects_a_non_regular_snapshot() {
        let dir = tempdir("insert-non-regular");
        File::create(dir.join("a.jpg")).unwrap();
        std::fs::create_dir(dir.join("folder.jpg")).unwrap();
        let mut folder = Folder::scan(&dir, by_name()).unwrap();

        assert_eq!(
            folder.insert(FileSnapshot::new(
                dir.join("folder.jpg"),
                SystemTime::UNIX_EPOCH,
                SnapshotKind::Other,
            )),
            None
        );
        assert_eq!(names(&folder), ["a.jpg"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn insertion_uses_prevalidated_metadata_without_filesystem_io() {
        let dir = tempdir("prevalidated-insert");
        File::create(dir.join("a.jpg")).unwrap();
        let mut navigation = Navigation::default();
        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        let appeared = dir.join("b.jpg");
        let snapshot = FileSnapshot::new(
            appeared.clone(),
            SystemTime::UNIX_EPOCH,
            SnapshotKind::Regular,
        );

        // The adapter owns filesystem validation. Removing the file proves
        // model insertion consumes only the captured value and cannot stat.
        File::create(&appeared).unwrap();
        std::fs::remove_file(&appeared).unwrap();

        assert_eq!(navigation.insert(snapshot), Some(1));
        assert_eq!(navigation.get(1), Some(appeared.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn navigation_of(name: &str, files: &[&str]) -> (PathBuf, Navigation) {
        let dir = tempdir(name);
        for file in files {
            File::create(dir.join(file)).unwrap();
        }
        let mut navigation = Navigation::default();
        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        (dir, navigation)
    }

    #[test]
    fn current_removal_keeps_the_nearest_position() {
        for (name, selected, removed, expected) in [
            ("first", 0, "a.jpg", Some((0, "b.jpg"))),
            ("middle", 1, "b.jpg", Some((1, "c.jpg"))),
            ("last", 2, "c.jpg", Some((1, "b.jpg"))),
        ] {
            let (dir, mut navigation) =
                navigation_of(&format!("remove-{name}"), &["a.jpg", "b.jpg", "c.jpg"]);
            navigation.select(selected).unwrap();

            let outcome = navigation.remove(&dir.join(removed));
            let destination = match outcome {
                RemovalOutcome::CurrentRemoved(destination) => destination,
                other => panic!("expected current removal, got {other:?}"),
            };
            let (index, filename) = expected.unwrap();
            let destination = destination.unwrap();
            assert_eq!(destination.index, index);
            assert_eq!(destination.path.file_name().unwrap(), filename);
            assert_eq!(navigation.current_index(), Some(index));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn removing_the_only_item_clears_the_destination() {
        let (dir, mut navigation) = navigation_of("remove-only", &["only.jpg"]);
        navigation.select(0).unwrap();
        assert_eq!(
            navigation.remove(&dir.join("only.jpg")),
            RemovalOutcome::CurrentRemoved(None)
        );
        assert!(navigation.is_empty());
        assert_eq!(navigation.current_path(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removal_before_current_preserves_the_logical_item() {
        let (dir, mut navigation) =
            navigation_of("remove-before-current", &["a.jpg", "b.jpg", "c.jpg"]);
        navigation.select(2).unwrap();
        assert_eq!(
            navigation.remove(&dir.join("a.jpg")),
            RemovalOutcome::CurrentPreserved
        );
        assert_eq!(navigation.current_index(), Some(1));
        assert_eq!(navigation.current_path(), Some(dir.join("c.jpg").as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pending_rename_updates_identity_before_metadata_without_io() {
        let (dir, mut navigation) = navigation_of("pending-rename", &["a.jpg", "z.jpg"]);
        navigation.select(0).unwrap();
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        let c = dir.join("c.jpg");
        // The model must work from its known entries, even without a directory.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(
            navigation.rename_pending(&a, &b),
            RenameOutcome::Renamed(_)
        ));
        assert_eq!(navigation.current_path(), Some(b.as_path()));
        assert!(navigation.index_of(&a).is_none());
        navigation.insert(FileSnapshot::new(
            a.clone(),
            SystemTime::UNIX_EPOCH,
            SnapshotKind::Regular,
        ));
        assert!(matches!(
            navigation.rename_pending(&b, &c),
            RenameOutcome::Renamed(_)
        ));
        assert_eq!(navigation.current_path(), Some(c.as_path()));
        assert!(navigation.index_of(&a).is_some());
        assert!(navigation.index_of(&b).is_none());
        let invalid = FileSnapshot::new(c.clone(), SystemTime::UNIX_EPOCH, SnapshotKind::Other);
        assert!(matches!(
            navigation.rename(&c, &c, Some(invalid)),
            RenameOutcome::Removed(Some(_))
        ));
        assert_eq!(navigation.current_path(), Some(dir.join("z.jpg").as_path()));
    }

    #[test]
    fn rename_returns_an_explicit_current_transition() {
        let (dir, mut navigation) = navigation_of("rename-current", &["a.jpg", "b.jpg", "c.jpg"]);
        navigation.select(1).unwrap();
        let renamed = dir.join("z.jpg");
        std::fs::rename(dir.join("b.jpg"), &renamed).unwrap();

        let outcome = navigation.rename(&dir.join("b.jpg"), &renamed, Some(snapshot(&renamed)));
        let RenameOutcome::Renamed(destination) = outcome else {
            panic!("expected a current rename, got {outcome:?}");
        };
        assert_eq!(destination.path, renamed);
        assert_eq!(destination.index, 2);
        assert_eq!(navigation.current_path(), Some(destination.path.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_to_unsupported_uses_the_current_removal_policy() {
        let (dir, mut navigation) =
            navigation_of("rename-unsupported", &["a.jpg", "b.jpg", "c.jpg"]);
        navigation.select(1).unwrap();
        let renamed = dir.join("b.txt");
        std::fs::rename(dir.join("b.jpg"), &renamed).unwrap();

        let outcome = navigation.rename(&dir.join("b.jpg"), &renamed, None);
        let RenameOutcome::Removed(Some(destination)) = outcome else {
            panic!("expected removal after unsupported rename, got {outcome:?}");
        };
        assert_eq!(destination.index, 1);
        assert_eq!(destination.path, dir.join("c.jpg"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn overwrite_rename_refreshes_either_affected_current_item() {
        for (name, selected) in [("source-current", 0), ("destination-current", 2)] {
            let (dir, mut navigation) =
                navigation_of(&format!("overwrite-{name}"), &["a.jpg", "b.jpg", "c.jpg"]);
            let stale = navigation.select(selected).unwrap().generation;
            let old = dir.join("a.jpg");
            let new = dir.join("c.jpg");
            std::fs::rename(&old, &new).unwrap();

            let RenameOutcome::Renamed(destination) =
                navigation.rename(&old, &new, Some(snapshot(&new)))
            else {
                panic!("an affected current item must be re-presented");
            };
            assert_eq!(navigation.len(), 2);
            assert_eq!(destination.index, 1);
            assert_eq!(destination.path, new);
            assert_eq!(navigation.current_path(), Some(destination.path.as_path()));
            assert!(!navigation.is_current_generation(stale));
            assert!(navigation.is_current_generation(destination.generation));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn destination_generation_rejects_stale_work() {
        let (dir, mut navigation) = navigation_of("stale", &["a.jpg", "b.jpg"]);
        let first = navigation.select(0).unwrap();
        assert!(navigation.is_current_generation(first.generation));

        let second = navigation.select(1).unwrap();
        assert!(!navigation.is_current_generation(first.generation));
        assert!(navigation.is_current_generation(second.generation));

        let replacement = tempdir("stale-replacement");
        File::create(replacement.join("c.jpg")).unwrap();
        navigation.install(Folder::scan(&replacement, by_name()).unwrap());
        assert!(!navigation.is_current_generation(second.generation));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&replacement).unwrap();
    }

    #[test]
    fn reinstalling_the_same_directory_creates_a_new_set_identity() {
        let dir = tempdir("set-identity");
        File::create(dir.join("a.jpg")).unwrap();
        let mut navigation = Navigation::default();
        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        let first = navigation.set_id().unwrap();

        navigation.install(Folder::scan(&dir, by_name()).unwrap());
        assert_ne!(navigation.set_id(), Some(first));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn selected_folder_and_viewer_destination_are_plain_model_state() {
        let (dir, mut navigation) = navigation_of("identity", &["a.jpg"]);
        assert_eq!(navigation.directory(), Some(dir.as_path()));
        let destination = navigation.select(0).unwrap();
        assert_eq!(destination.path, dir.join("a.jpg"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

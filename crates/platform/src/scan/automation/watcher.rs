use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use notify::{
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind, RenameMode},
};
use uuid::Uuid;

use super::super::{
    Settings,
    files::{self, Root},
    store,
};
use crate::pg::{Error, Pg};

type Hints = BTreeSet<(Uuid, String)>;
const EVENT_LIMIT: usize = 1024;

pub(super) struct Changes {
    registry: Option<Registry>,
    events: Arc<Mutex<Inbox>>,
    repair: bool,
    refreshed: Option<Instant>,
}

// This lock is only held to record an event or swap the batch. No
// filesystem or database operations may run under it. Deduplicate *before*
// applying the bound: one busy book must not displace a directory arrival.
#[derive(Default)]
struct Inbox {
    roots: BTreeSet<PathBuf>,
    batch: Batch,
}

#[derive(Default)]
struct Batch {
    events: Vec<Event>,
    writes: BTreeSet<PathBuf>,
    overflow: bool,
    repair: bool,
}

impl Inbox {
    fn push(&mut self, notification: notify::Result<Event>) {
        let batch = &mut self.batch;
        let event = match notification {
            Ok(event) if !event.need_rescan() => event,
            _ => {
                batch.overflow = true;
                batch.repair = true;
                return;
            }
        };
        if !matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Modify(_)
                | EventKind::Remove(_)
                | EventKind::Access(AccessKind::Close(AccessMode::Write))
        ) {
            return;
        }
        let mut structural = true;
        if let [path] = event.paths.as_slice()
            && let Some(name) = path.file_name()
            && name != ".ignore"
            && name != files::MARKER
            && !self.roots.contains(path)
        {
            if files::hidden(name) {
                return;
            }
            // Directory arrivals, moves and marker changes retain their
            // order. Ordinary writes only need one representative per
            // directory, except for loose books directly under a root.
            if matches!(
                event.kind,
                EventKind::Create(CreateKind::File)
                    | EventKind::Modify(ModifyKind::Data(_))
                    | EventKind::Remove(RemoveKind::File)
                    | EventKind::Access(_)
            ) || matches!(
                event.kind,
                EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Name(RenameMode::To))
            ) && files::audio(path)
            {
                if !relevant(path) {
                    return;
                }
                let key = path
                    .parent()
                    .filter(|dir| !self.roots.contains(*dir))
                    .unwrap_or(path);
                if batch.writes.contains(key) {
                    return;
                }
                structural = false;
                if batch.events.len() < EVENT_LIMIT {
                    batch.writes.insert(key.to_owned());
                }
            }
        }
        if batch.events.len() >= EVENT_LIMIT {
            batch.overflow = true;
            batch.repair |= structural;
            return;
        }
        batch.events.push(event);
    }
}

struct Registry {
    watcher: RecommendedWatcher,
    watched: BTreeMap<PathBuf, Uuid>,
    roots: BTreeMap<Uuid, Root>,
    ignored: BTreeSet<PathBuf>,
}

impl Changes {
    pub fn new() -> Self {
        let events = Arc::new(Mutex::new(Inbox::default()));
        let inbox = events.clone();
        let watcher = notify::recommended_watcher(move |result| {
            inbox.lock().expect("watch inbox").push(result);
        });
        if watcher.is_err() {
            tracing::warn!(event = "scan_watcher_unavailable");
        }
        Self {
            registry: watcher.ok().map(|watcher| Registry {
                watcher,
                watched: BTreeMap::new(),
                roots: BTreeMap::new(),
                ignored: BTreeSet::new(),
            }),
            events,
            repair: false,
            refreshed: None,
        }
    }

    pub async fn collect(
        &mut self,
        pg: &Pg,
        settings: &Settings,
        pending: &mut Hints,
    ) -> Result<(), Error> {
        if self.registry.is_none() {
            return Ok(());
        }
        let limit = settings.watch_dirs;
        let mut entries = settings.scan_entries;
        let refresh = self
            .refreshed
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(5));
        let configured = if refresh {
            let roots = store::root_list(pg, limit).await?;
            self.refreshed = Some(Instant::now());
            Some(roots)
        } else {
            None
        };
        let Batch {
            events,
            overflow,
            repair,
            ..
        } = {
            let mut inbox = self.events.lock().expect("watch inbox");
            if let Some(roots) = &configured {
                inbox.roots = roots
                    .iter()
                    .map(|root| PathBuf::from(&root.absolute_path))
                    .collect();
            }
            std::mem::take(&mut inbox.batch)
        };
        // With sustained loss of directory events, repair at most once per
        // refresh. Dropping file writes only requires a data reconciliation.
        self.repair |= repair;
        let rebuild = refresh && std::mem::take(&mut self.repair);
        if events.is_empty() && !overflow && !refresh {
            return Ok(());
        }
        let mut registry = self.registry.take().expect("registered watcher");
        let (registry, hints, discovered) = tokio::task::spawn_blocking(move || {
            let mut hints = Hints::new();
            let mut discovered = 0;
            if let Some(roots) = configured {
                if rebuild {
                    let old = std::mem::take(&mut registry.roots);
                    for root in old.values() {
                        registry.remove(Path::new(&root.absolute_path));
                    }
                }
                discovered += registry.refresh(roots, limit, &mut entries);
            }
            if overflow || rebuild {
                // A lost path must trigger reconciliation even on a backend
                // which does not report the original file event again. Cover
                // the gap up to the registration repair as well.
                for id in registry.roots.keys() {
                    hints.insert((*id, String::new()));
                }
            }
            for event in events {
                discovered += registry.observe(event, limit, &mut entries, &mut hints);
            }
            (registry, hints, discovered)
        })
        .await
        .map_err(|_| Error::Scan("SCAN_WATCH_FAILED"))?;
        if overflow {
            pg.metrics().scan_event("watch_overflow", 1);
        }
        if discovered > 0 {
            pg.metrics().scan_event("watch_directory", discovered);
        }
        // Limit retained paths during a temporary database outage.
        for (id, path) in hints {
            pending.insert((
                id,
                if pending.len() >= 8192 {
                    String::new()
                } else {
                    path
                },
            ));
        }
        self.registry = Some(registry);
        Ok(())
    }
}

impl Registry {
    fn remove(&mut self, path: &Path) {
        self.ignored.retain(|dir| !dir.starts_with(path));
        self.watched.retain(|dir, _| {
            if !dir.starts_with(path) {
                return true;
            }
            let _ = self.watcher.unwatch(dir);
            false
        });
    }

    fn refresh(&mut self, roots: Vec<Root>, limit: usize, entries: &mut usize) -> u64 {
        let mut configured = BTreeMap::new();
        for mut root in roots {
            // A scan generation is not a change to a watch registration.
            root.generation = 0;
            configured.insert(root.root_id, root);
        }
        for (id, old) in std::mem::take(&mut self.roots) {
            if configured.get(&id) != Some(&old) {
                self.remove(Path::new(&old.absolute_path));
            }
        }
        self.roots = configured;
        let missing: Vec<_> = self
            .roots
            .values()
            .filter(|r| self.watched.get(Path::new(&r.absolute_path)) != Some(&r.root_id))
            .cloned()
            .collect();
        // Preserve a slot for each binding even when a newly configured
        // root arrives after descendants have already used the budget.
        let spare = limit.saturating_sub(missing.len());
        if self.watched.len() > spare {
            let mut drop: Vec<_> = self
                .watched
                .keys()
                .filter(|dir| {
                    !self
                        .roots
                        .values()
                        .any(|r| Path::new(&r.absolute_path) == dir.as_path())
                })
                .cloned()
                .collect();
            drop.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
            for dir in drop.into_iter().take(self.watched.len() - spare) {
                self.remove(&dir);
            }
        }
        let mut discovered = 0;
        let mut remaining = missing.len();
        for root in missing {
            remaining -= 1;
            discovered += self.register(&root, PathBuf::new(), limit - remaining, entries, None);
        }
        discovered
    }

    // Only startup, a binding change or a newly arrived subtree requires a
    // walk. Register each parent before reading its children to close the
    // race with a concurrently created book.
    fn register(
        &mut self,
        root: &Root,
        dir: PathBuf,
        limit: usize,
        entries: &mut usize,
        mut hints: Option<&mut Hints>,
    ) -> u64 {
        let Ok(pin) = root.open() else {
            if let Some(h) = hints {
                h.insert((root.root_id, String::new()));
            }
            return 0;
        };
        let mut todo = VecDeque::from([dir]);
        let mut discovered = 0;
        while let Some(relative) = todo.pop_front() {
            let path = Path::new(&root.absolute_path).join(&relative);
            if self.watched.contains_key(&path) {
                continue;
            }
            if self.watched.len() >= limit {
                if let Some(h) = hints.as_deref_mut() {
                    h.insert((root.root_id, String::new()));
                }
                break;
            }
            let handle = match files::relative(&pin, &relative, true) {
                Ok(handle) => handle,
                Err(error) => {
                    // A new directory may be private until the producer
                    // finishes copying. A real read failure needs a check.
                    if error.kind() != std::io::ErrorKind::NotFound
                        && let Some(h) = hints.as_deref_mut()
                    {
                        h.insert((root.root_id, String::new()));
                    }
                    continue;
                }
            };
            if self
                .watcher
                .watch(&path, RecursiveMode::NonRecursive)
                .is_err()
            {
                if let Some(h) = hints.as_deref_mut() {
                    h.insert((root.root_id, String::new()));
                }
                continue;
            }
            self.watched.insert(path.clone(), root.root_id);
            discovered += 1;
            if !relative.as_os_str().is_empty() && files::ignored(&handle).unwrap_or(true) {
                self.ignored.insert(path);
                continue;
            }
            let Ok(children) = fs::read_dir(format!("/proc/self/fd/{}", handle.as_raw_fd())) else {
                if let Some(h) = hints.as_deref_mut() {
                    h.insert((root.root_id, String::new()));
                }
                continue;
            };
            let mut audio = false;
            for child in children.flatten() {
                if *entries == 0 {
                    if let Some(h) = hints.as_deref_mut() {
                        h.insert((root.root_id, String::new()));
                    }
                    return discovered;
                }
                *entries -= 1;
                let name = child.file_name();
                if files::hidden(&name) {
                    continue;
                }
                let Ok(kind) = child.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    if todo.len() + self.watched.len() < limit {
                        todo.push_back(relative.join(name));
                    } else if let Some(h) = hints.as_deref_mut() {
                        h.insert((root.root_id, String::new()));
                    }
                } else if hints.is_some() && kind.is_file() && files::audio(Path::new(&name)) {
                    audio = true;
                }
            }
            if audio && let Some(h) = hints.as_deref_mut() {
                h.insert((root.root_id, book_path(&relative)));
            }
        }
        discovered
    }

    fn observe(
        &mut self,
        event: Event,
        limit: usize,
        entries: &mut usize,
        hints: &mut Hints,
    ) -> u64 {
        let mut discovered = 0;
        for (index, path) in event.paths.into_iter().enumerate() {
            let Some(&id) = path.ancestors().find_map(|p| self.watched.get(p)) else {
                continue;
            };
            let Some(root) = self.roots.get(&id).cloned() else {
                continue;
            };
            let Ok(relative) = path.strip_prefix(&root.absolute_path) else {
                continue;
            };
            let name = relative.file_name().unwrap_or_default();
            let removing = matches!(
                event.kind,
                EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From))
            ) || matches!(
                event.kind,
                EventKind::Modify(ModifyKind::Name(RenameMode::Both))
            ) && index == 0;
            if relative.as_os_str().is_empty() || name == files::MARKER {
                hints.insert((id, String::new()));
                if removing && relative.as_os_str().is_empty() {
                    self.remove(&path);
                }
                continue;
            }
            if name == ".ignore" {
                if let Some(parent) = relative.parent().filter(|p| !p.as_os_str().is_empty()) {
                    let absolute = Path::new(&root.absolute_path).join(parent);
                    if !absolute
                        .ancestors()
                        .skip(1)
                        .any(|a| self.ignored.contains(a))
                    {
                        hints.insert((id, String::new()));
                        self.remove(&absolute);
                        discovered += self.register(&root, parent.to_owned(), limit, entries, None);
                    }
                }
                continue;
            }
            if files::hidden(name) || path.ancestors().any(|a| self.ignored.contains(a)) {
                // Temporary trees are invisible. The destination event of
                // an atomic rename is handled independently below.
                continue;
            }
            if removing
                && (self.watched.contains_key(&path)
                    || matches!(event.kind, EventKind::Remove(RemoveKind::Folder)))
            {
                self.remove(&path);
                hints.insert((id, String::new()));
                continue;
            }
            let arriving = matches!(event.kind, EventKind::Create(CreateKind::Folder))
                || (!removing
                    && !self.watched.contains_key(&path)
                    && matches!(
                        event.kind,
                        // chmod after a private upload can be the only
                        // signal that this subtree is now accessible.
                        EventKind::Modify(ModifyKind::Name(_) | ModifyKind::Metadata(_))
                            | EventKind::Create(CreateKind::Any)
                    )
                    && !files::audio(relative)
                    && root
                        .open()
                        .is_ok_and(|pin| match files::relative(&pin, relative, true) {
                            Ok(_) => true,
                            Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
                        }));
            if arriving {
                discovered +=
                    self.register(&root, relative.to_owned(), limit, entries, Some(hints));
                continue;
            }
            if !self.watched.contains_key(&path) && !relevant(relative) {
                continue;
            }
            let parent = relative.parent().unwrap_or(Path::new(""));
            let hint = if self.watched.contains_key(&path)
                || (parent.as_os_str().is_empty() && files::audio(relative) && !removing)
            {
                book_path(relative)
            } else {
                book_path(parent)
            };
            hints.insert((id, hint));
        }
        discovered
    }
}

fn relevant(path: &Path) -> bool {
    if files::audio(path) {
        return true;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "desc.txt" | "reader.txt" | "metadata.json" | "book.json"
    ) || lower.ends_with(".book.json")
        || lower
            .rsplit_once('.')
            .is_some_and(|(_, ext)| matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "opf" | "nfo"))
}

pub(super) fn book_path(path: &Path) -> String {
    let path = if files::disc_name(path) {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(path)
    } else {
        path
    };
    path.to_str()
        .filter(|s| s.len() <= 4096 && path.components().count() <= 48)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, path: &str) -> Event {
        Event::new(kind).add_path(PathBuf::from(path))
    }

    #[test]
    fn writes_collapse_by_book_without_losing_loose_books_or_markers() {
        let mut inbox = Inbox::default();
        inbox.roots.insert(PathBuf::from("/root"));
        let file = EventKind::Create(CreateKind::File);
        let moved = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        let folder = EventKind::Create(CreateKind::Folder);
        for n in 0..2 * EVENT_LIMIT {
            inbox.push(Ok(event(folder, &format!("/root/book/.upload-{n}"))));
            inbox.push(Ok(event(moved, &format!("/root/book/{n}.mp3"))));
            inbox.push(Ok(event(file, &format!("/root/book/{n}.mp3"))));
        }
        inbox.push(Ok(event(file, "/root/a.mp3")));
        inbox.push(Ok(event(file, "/root/b.mp3")));
        inbox.push(Ok(event(file, "/root/book/.ignore")));
        inbox.push(Ok(event(folder, "/root/next")));
        assert_eq!(inbox.batch.events.len(), 5);
        assert!(!inbox.batch.overflow);
        assert!(!inbox.batch.repair);
    }

    #[test]
    fn only_loss_of_structure_requires_registration_repair() {
        let mut inbox = Inbox::default();
        inbox.roots.insert(PathBuf::from("/root"));
        for n in 0..=EVENT_LIMIT {
            inbox.push(Ok(event(
                EventKind::Create(CreateKind::File),
                &format!("/root/{n}.mp3"),
            )));
        }
        assert!(inbox.batch.overflow);
        assert!(!inbox.batch.repair);
        inbox.push(Ok(event(
            EventKind::Remove(RemoveKind::Folder),
            "/root/book",
        )));
        assert!(inbox.batch.repair);
        assert_eq!(inbox.batch.events.len(), EVENT_LIMIT);
        assert_eq!(inbox.batch.writes.len(), EVENT_LIMIT);
    }
}

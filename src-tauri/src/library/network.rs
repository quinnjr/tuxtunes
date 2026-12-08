//! Network libraries: music that lives on a NAS and is reached through
//! a mounted share (an fstab/autofs SMB or NFS mount, a gvfs mount, a
//! Windows drive letter or UNC path).
//!
//! TuxTunes plays these tracks where they are. A network library is a
//! registered folder, and every track whose `file_path` is under it
//! differs from a local track in four ways:
//!
//! * **Added in place.** Copy-on-add, consolidate and organize-on-edit
//!   leave the file alone. Copying the whole NAS into the managed
//!   library folder would defeat the point.
//! * **Offline is not missing.** A share can be unmounted, asleep or
//!   out of Wi-Fi range. While its root is unreachable, play and Verify
//!   report the library as offline instead of flagging every track
//!   `missing_source`.
//! * **Bounded waits.** A hard NFS mount whose server has gone away can
//!   block a `stat` indefinitely, so every filesystem touch here runs on
//!   the blocking pool under a timeout. A timed-out probe leaves its
//!   blocking thread parked until the kernel gives up; that is the
//!   price of not freezing the caller.
//! * **No content re-hash.** Verify confirms the file is there, without
//!   reading the whole library back over the network.
//!
//! The list lives in the `preferences` table under
//! [`preferences::KEY_NETWORK_LIBRARIES`], so registering a library
//! needs no schema change. Membership is decided lexically from the
//! path strings: canonicalizing would touch the mount, which is exactly
//! what must not happen while the share is down.

use crate::db::preferences::{self, PreferencesError};
use prax_sqlite::raw::SqliteRawEngine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a root probe may take before the share counts as not
/// responding. A healthy mount lists its root in milliseconds; a NAS
/// waking its disks can take a few seconds.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// How long a single file check before playback may take. Shorter than
/// a root probe: the user is waiting on the click.
pub const FILE_TIMEOUT: Duration = Duration::from_secs(5);

/// A registered network library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkLibrary {
    /// Display name, e.g. "NAS".
    pub name: String,
    /// Absolute path of the mounted folder, as the user picked it.
    pub root: String,
    /// The same folder resolved by the filesystem when it was added
    /// (symlinks followed; on Windows a mapped drive becomes its UNC
    /// path). Paths spelled the canonical way, as `tuxtunes-cli import`
    /// stores them, still match. `None` when the share was down at the
    /// time or the two spellings agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_root: Option<String>,
}

impl NetworkLibrary {
    /// Whether `path` lies inside this library under either spelling.
    pub fn contains(&self, path: &Path) -> bool {
        is_under(Path::new(&self.root), path)
            || self
                .canonical_root
                .as_deref()
                .is_some_and(|c| is_under(Path::new(c), path))
    }
}

/// Serializes read-modify-write of the stored list, so two concurrent
/// adds (or an add and a remove) cannot drop one another's change.
static LIST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether a library's root can be reached right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    /// The root lists and has something in it.
    Online,
    /// The root is gone, unreadable, or an empty mount point (what an
    /// unmounted share usually leaves behind).
    Offline,
    /// The probe did not finish within [`PROBE_TIMEOUT`]: a hung mount.
    NotResponding,
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error(transparent)]
    Prefs(#[from] PreferencesError),
    #[error("choose an absolute folder path")]
    NotAbsolute,
    #[error("{0} is already inside the network library “{1}”")]
    InsideExisting(String, String),
    #[error("{0} contains the network library “{1}”; remove that one first")]
    ContainsExisting(String, String),
    #[error(
        "{0} overlaps the managed library folder ({1}); TuxTunes moves and renames files \
         there, so it cannot also be a network library"
    )]
    OverlapsManagedRoot(String, String),
    #[error("no network library is registered at {0}")]
    NotFound(String),
}

/// Registered libraries, in the order they were added.
pub async fn list(engine: &SqliteRawEngine) -> Result<Vec<NetworkLibrary>, PreferencesError> {
    Ok(
        preferences::get::<Vec<NetworkLibrary>>(engine, preferences::KEY_NETWORK_LIBRARIES)
            .await?
            .unwrap_or_default(),
    )
}

/// Register `root` as a network library. The name defaults to the
/// folder's last component. Does not scan: see
/// [`crate::library::ingest::add_folder`].
pub async fn add(
    engine: &SqliteRawEngine,
    name: Option<&str>,
    root: &Path,
) -> Result<NetworkLibrary, NetworkError> {
    if !root.is_absolute() {
        return Err(NetworkError::NotAbsolute);
    }
    let root_str = trim_trailing_separators(&root.to_string_lossy()).to_string();
    // Resolve the root first, bounded since the share may be the hung
    // thing: the overlap checks below must see both spellings. A failure
    // just means only the picked spelling is known.
    let canonical_root = {
        let p = PathBuf::from(&root_str);
        bounded(PROBE_TIMEOUT, move || std::fs::canonicalize(p))
            .await
            .and_then(Result::ok)
            .map(|c| c.to_string_lossy().into_owned())
            .filter(|c| !same_root(c, &root_str))
    };
    let candidate = NetworkLibrary {
        name: String::new(),
        root: root_str.clone(),
        canonical_root: canonical_root.clone(),
    };
    let spellings: Vec<&str> = std::iter::once(root_str.as_str())
        .chain(canonical_root.as_deref())
        .collect();

    let _guard = LIST_LOCK.lock().await;
    let mut libs = list(engine).await?;

    for lib in &libs {
        if spellings.iter().any(|s| lib.contains(Path::new(s))) {
            return Err(NetworkError::InsideExisting(root_str, lib.name.clone()));
        }
        let theirs = std::iter::once(lib.root.as_str()).chain(lib.canonical_root.as_deref());
        if theirs.into_iter().any(|t| candidate.contains(Path::new(t))) {
            return Err(NetworkError::ContainsExisting(root_str, lib.name.clone()));
        }
    }

    let managed = preferences::get_library_root(engine).await?;
    if candidate.contains(&managed) || spellings.iter().any(|s| is_under(&managed, Path::new(s))) {
        return Err(NetworkError::OverlapsManagedRoot(
            root_str,
            managed.display().to_string(),
        ));
    }

    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_name(Path::new(&root_str)));
    let lib = NetworkLibrary {
        name,
        root: root_str,
        canonical_root,
    };
    libs.push(lib.clone());
    preferences::set(engine, preferences::KEY_NETWORK_LIBRARIES, &libs).await?;
    Ok(lib)
}

/// Unregister the library at `root`. Its tracks stay in the library
/// and become ordinary local-path tracks.
pub async fn remove(engine: &SqliteRawEngine, root: &str) -> Result<(), NetworkError> {
    let _guard = LIST_LOCK.lock().await;
    let mut libs = list(engine).await?;
    let before = libs.len();
    libs.retain(|l| !same_root(&l.root, root));
    if libs.len() == before {
        return Err(NetworkError::NotFound(root.to_string()));
    }
    preferences::set(engine, preferences::KEY_NETWORK_LIBRARIES, &libs).await?;
    Ok(())
}

/// The library `path` belongs to, if any.
pub fn find<'a>(libs: &'a [NetworkLibrary], path: &Path) -> Option<&'a NetworkLibrary> {
    libs.iter().find(|l| l.contains(path))
}

/// `path` respelled under its library's picked root, whichever way it
/// reaches the library (the picked spelling, the canonical root, or a
/// `\\?\` verbatim form of either). Rows are deduplicated on the exact
/// `file_path` string, so `tuxtunes-cli import` (which canonicalizes its
/// arguments) must store the spelling the GUI stores. `None` when
/// `path` is in no library.
pub fn to_library_spelling(libs: &[NetworkLibrary], path: &Path) -> Option<PathBuf> {
    let lib = find(libs, path)?;
    let matched = if is_under(Path::new(&lib.root), path) {
        lib.root.as_str()
    } else {
        lib.canonical_root.as_deref()?
    };
    // Every spelling of a root (drive, `\\?\` drive, UNC, verbatim UNC)
    // puts the server/share or drive in the prefix component, so the
    // plain segments line up: skip as many as the matched root has and
    // keep the rest. Only plain segments are carried over, so a root
    // component left behind by a verbatim prefix cannot replace the
    // picked root.
    let depth = normal_segments(Path::new(matched)).count();
    let mut out = PathBuf::from(&lib.root);
    for seg in normal_segments(path).skip(depth) {
        out.push(seg);
    }
    Some(out)
}

fn normal_segments(p: &Path) -> impl Iterator<Item = &std::ffi::OsStr> {
    p.components().filter_map(|c| match c {
        std::path::Component::Normal(seg) => Some(seg),
        _ => None,
    })
}

/// The library `path` belongs to, read fresh from preferences. A
/// preference read failure is logged and treated as "not a network
/// path", which degrades to the pre-existing local behaviour.
pub async fn library_for(engine: &SqliteRawEngine, path: &Path) -> Option<NetworkLibrary> {
    match list(engine).await {
        Ok(libs) => find(&libs, path).cloned(),
        Err(e) => {
            log::warn!("network libraries: could not read the list: {e}");
            None
        }
    }
}

/// Whether `path` is inside `root`, compared component by component
/// without touching the filesystem. Case-insensitive on Windows, where
/// both separators are accepted. An empty or relative root never
/// matches.
pub fn is_under(root: &Path, path: &Path) -> bool {
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return false;
    }
    let root = normalize(&root.to_string_lossy());
    let path = normalize(&path.to_string_lossy());
    if path == root {
        return true;
    }
    // The root of a drive or filesystem already ends in a separator.
    if root.ends_with('/') {
        return path.starts_with(&root);
    }
    path.len() > root.len() && path.starts_with(&root) && path.as_bytes()[root.len()] == b'/'
}

/// Whether two root strings name the same folder, compared the way
/// [`is_under`] compares.
pub fn same_root(a: &str, b: &str) -> bool {
    normalize(a) == normalize(b)
}

/// Comparison form of a path string: trailing separators dropped, and
/// on Windows the verbatim prefix that `canonicalize` adds removed
/// (`\\?\UNC\nas\x` becomes `\\nas\x`, `\\?\Z:\x` becomes `Z:\x`), `\`
/// folded to `/`, and case folded.
fn normalize(s: &str) -> String {
    let s = if cfg!(windows) {
        let s = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = s.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            s.to_string()
        };
        s.replace('\\', "/").to_lowercase()
    } else {
        s.to_string()
    };
    let trimmed = s.trim_end_matches('/');
    if trimmed.is_empty() || (cfg!(windows) && trimmed.ends_with(':')) {
        // "/" or "C:/": keep the separator so the root stays a root.
        format!("{trimmed}/")
    } else {
        trimmed.to_string()
    }
}

fn trim_trailing_separators(s: &str) -> &str {
    let seps: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    let trimmed = s.trim_end_matches(seps);
    if trimmed.is_empty() || (cfg!(windows) && trimmed.ends_with(':')) {
        s
    } else {
        trimmed
    }
}

fn default_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

/// Run a blocking filesystem check under `timeout`. `None` means it did
/// not finish in time (or its task panicked).
async fn bounded<T, F>(timeout: Duration, f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match tokio::time::timeout(timeout, tokio::task::spawn_blocking(f)).await {
        Ok(Ok(v)) => Some(v),
        Ok(Err(e)) => {
            log::warn!("network libraries: filesystem check panicked: {e}");
            None
        }
        Err(_) => None,
    }
}

/// Probe a library root.
pub async fn probe(root: &Path) -> Availability {
    probe_with_timeout(root, PROBE_TIMEOUT).await
}

pub async fn probe_with_timeout(root: &Path, timeout: Duration) -> Availability {
    let root = root.to_path_buf();
    let listed = bounded(timeout, move || {
        std::fs::read_dir(&root).map(|mut it| it.next().is_some())
    })
    .await;
    match listed {
        Some(Ok(true)) => Availability::Online,
        // An empty root is what an unmounted mount point looks like. A
        // share that is mounted but genuinely empty has nothing to play
        // either, so calling it offline loses nothing.
        Some(Ok(false)) | Some(Err(_)) => Availability::Offline,
        None => Availability::NotResponding,
    }
}

/// Whether a track's file can be played right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reachability {
    /// The file is there.
    Present,
    /// The file is gone (for a network track: its share is up, and the
    /// file is still not there).
    Missing,
    /// The track's network library is offline or not responding; the
    /// file's own state is unknown.
    Unreachable {
        library: String,
        availability: Availability,
    },
}

impl Reachability {
    /// The message the UI shows for an unplayable track, or `None` when
    /// the file is present. The frontend keys on the wording: "File not
    /// found" flags the row, and "The network library " stops
    /// auto-advance (`isNetworkUnreachable` in playback.service.ts).
    pub fn error_message(&self, file_path: &str) -> Option<String> {
        match self {
            Self::Present => None,
            Self::Missing => Some(format!("File not found: {file_path}")),
            Self::Unreachable {
                library,
                availability: Availability::NotResponding,
            } => Some(format!(
                "The network library “{library}” is not responding. Check the connection to \
                 the NAS and try again."
            )),
            Self::Unreachable { library, .. } => Some(format!(
                "The network library “{library}” is offline. Make sure the share is mounted, \
                 then try again."
            )),
        }
    }
}

/// Check a track's file before handing it to the player.
///
/// A local path keeps the plain `is_file` check. A path inside a
/// network library is checked under [`FILE_TIMEOUT`]; when it is not
/// there, the library root is probed to tell a missing file from a
/// share that is down.
pub async fn check_file(engine: &SqliteRawEngine, file_path: &str) -> Reachability {
    let path = PathBuf::from(file_path);
    let Some(lib) = library_for(engine, &path).await else {
        return if path.is_file() {
            Reachability::Present
        } else {
            Reachability::Missing
        };
    };
    check_network_file(&lib, path, FILE_TIMEOUT, PROBE_TIMEOUT).await
}

async fn check_network_file(
    lib: &NetworkLibrary,
    path: PathBuf,
    file_timeout: Duration,
    probe_timeout: Duration,
) -> Reachability {
    match bounded(file_timeout, move || path.is_file()).await {
        Some(true) => Reachability::Present,
        Some(false) => match probe_with_timeout(Path::new(&lib.root), probe_timeout).await {
            Availability::Online => Reachability::Missing,
            availability => Reachability::Unreachable {
                library: lib.name.clone(),
                availability,
            },
        },
        None => Reachability::Unreachable {
            library: lib.name.clone(),
            availability: Availability::NotResponding,
        },
    }
}

/// Outcome of a presence check on a file inside an online library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Missing,
    /// The check failed for a reason other than "not found" (a dropped
    /// connection, permission flap) or timed out.
    Unknown,
}

/// Presence check used by Verify: one `stat`, no content read.
pub async fn presence(path: &Path, timeout: Duration) -> Presence {
    let p = path.to_path_buf();
    match bounded(timeout, move || std::fs::metadata(&p)).await {
        Some(Ok(meta)) if meta.is_file() => Presence::Present,
        Some(Ok(_)) => Presence::Missing,
        Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Presence::Missing,
        Some(Err(_)) | None => Presence::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn abs(p: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:{}", p.replace('/', "\\")))
        } else {
            PathBuf::from(p)
        }
    }

    #[test]
    fn is_under_matches_whole_components_only() {
        let root = abs("/mnt/nas/music");
        assert!(is_under(&root, &abs("/mnt/nas/music")));
        assert!(is_under(&root, &abs("/mnt/nas/music/A/B.flac")));
        assert!(!is_under(&root, &abs("/mnt/nas/music2/B.flac")));
        assert!(!is_under(&root, &abs("/mnt/nas")));
        assert!(!is_under(Path::new("relative"), Path::new("relative/x")));
        assert!(!is_under(Path::new(""), &abs("/x")));
    }

    #[test]
    fn is_under_ignores_trailing_separators_on_the_root() {
        let root = PathBuf::from(format!("{}/", abs("/mnt/nas").display()));
        assert!(is_under(&root, &abs("/mnt/nas/a.flac")));
    }

    #[cfg(windows)]
    #[test]
    fn is_under_is_case_and_separator_insensitive_on_windows() {
        assert!(is_under(
            Path::new(r"\\NAS\Music"),
            Path::new(r"\\nas\music\Artist\01.flac")
        ));
        assert!(is_under(
            Path::new("Z:/Music"),
            Path::new(r"z:\music\a.flac")
        ));
        assert!(is_under(Path::new(r"Z:\"), Path::new(r"Z:\a.flac")));
    }

    async fn tmp_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn add_list_remove_round_trip() {
        let (_d, db) = tmp_db().await;
        assert!(list(&db.engine).await.unwrap().is_empty());

        let lib = add(&db.engine, None, &abs("/mnt/nas/music/"))
            .await
            .unwrap();
        assert_eq!(lib.name, "music");
        assert_eq!(Path::new(&lib.root), abs("/mnt/nas/music"));

        add(&db.engine, Some(" Office NAS "), &abs("/mnt/other"))
            .await
            .unwrap();
        let libs = list(&db.engine).await.unwrap();
        assert_eq!(libs.len(), 2);
        assert_eq!(libs[1].name, "Office NAS");

        remove(&db.engine, &abs("/mnt/nas/music").to_string_lossy())
            .await
            .unwrap();
        assert_eq!(list(&db.engine).await.unwrap().len(), 1);
        assert!(matches!(
            remove(&db.engine, "/nope").await,
            Err(NetworkError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn add_rejects_overlaps_and_relative_paths() {
        let (_d, db) = tmp_db().await;
        add(&db.engine, None, &abs("/mnt/nas")).await.unwrap();
        assert!(matches!(
            add(&db.engine, None, &abs("/mnt/nas/music")).await,
            Err(NetworkError::InsideExisting(..))
        ));
        assert!(matches!(
            add(&db.engine, None, &abs("/mnt")).await,
            Err(NetworkError::ContainsExisting(..))
        ));
        assert!(matches!(
            add(&db.engine, None, Path::new("music")).await,
            Err(NetworkError::NotAbsolute)
        ));

        let managed = abs("/srv/library");
        preferences::set_library_root(&db.engine, &managed)
            .await
            .unwrap();
        assert!(matches!(
            add(&db.engine, None, &abs("/srv/library/nas")).await,
            Err(NetworkError::OverlapsManagedRoot(..))
        ));
        assert!(matches!(
            add(&db.engine, None, &abs("/srv")).await,
            Err(NetworkError::OverlapsManagedRoot(..))
        ));
    }

    #[tokio::test]
    async fn probe_tells_online_from_offline() {
        let dir = tempfile::tempdir().unwrap();
        // An empty folder is what an unmounted mount point looks like.
        assert_eq!(probe(dir.path()).await, Availability::Offline);
        std::fs::write(dir.path().join("a.flac"), b"x").unwrap();
        assert_eq!(probe(dir.path()).await, Availability::Online);
        assert_eq!(probe(&dir.path().join("gone")).await, Availability::Offline);
    }

    #[tokio::test]
    async fn check_file_separates_missing_from_offline() {
        let (dir, db) = tmp_db().await;
        let share = dir.path().join("share");
        std::fs::create_dir(&share).unwrap();
        add(&db.engine, Some("NAS"), &share).await.unwrap();

        // Share mounted but empty (unmounted mount point): offline, not
        // missing, so the track is not flagged.
        let track = share.join("01.flac");
        let r = check_file(&db.engine, &track.to_string_lossy()).await;
        assert_eq!(
            r,
            Reachability::Unreachable {
                library: "NAS".into(),
                availability: Availability::Offline
            }
        );
        assert!(r.error_message("x").unwrap().contains("offline"));

        // Share up, this file absent: genuinely missing.
        std::fs::write(share.join("02.flac"), b"x").unwrap();
        assert_eq!(
            check_file(&db.engine, &track.to_string_lossy()).await,
            Reachability::Missing
        );

        std::fs::write(&track, b"x").unwrap();
        assert_eq!(
            check_file(&db.engine, &track.to_string_lossy()).await,
            Reachability::Present
        );

        // A local path keeps the plain check.
        let local = dir.path().join("local.flac");
        assert_eq!(
            check_file(&db.engine, &local.to_string_lossy()).await,
            Reachability::Missing
        );
    }

    #[tokio::test]
    async fn a_check_that_hangs_gives_up_at_the_timeout() {
        // A sleeping closure stands in for a stat on a hung mount.
        let started = std::time::Instant::now();
        let r = bounded(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_millis(500));
        })
        .await;
        assert!(r.is_none());
        assert!(started.elapsed() < Duration::from_millis(400));

        let msg = Reachability::Unreachable {
            library: "NAS".into(),
            availability: Availability::NotResponding,
        }
        .error_message("x")
        .unwrap();
        assert!(msg.contains("not responding"), "{msg}");
    }

    #[tokio::test]
    async fn presence_distinguishes_present_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.flac");
        assert_eq!(presence(&f, FILE_TIMEOUT).await, Presence::Missing);
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(presence(&f, FILE_TIMEOUT).await, Presence::Present);
        assert_eq!(presence(dir.path(), FILE_TIMEOUT).await, Presence::Missing);
    }

    #[cfg(windows)]
    #[test]
    fn canonicalized_windows_spellings_match_the_picked_root() {
        assert!(is_under(
            Path::new(r"\\nas\music"),
            Path::new(r"\\?\UNC\nas\music\a.flac")
        ));
        assert!(is_under(
            Path::new(r"Z:\Music"),
            Path::new(r"\\?\Z:\Music\a.flac")
        ));
        // Picked as a UNC path or a plain drive: the canonical form only
        // adds `\\?\`, so no canonical root is stored, and the CLI's
        // spelling must still be folded onto the picked one.
        let unc = [NetworkLibrary {
            name: "NAS".into(),
            root: r"\\nas\music".into(),
            canonical_root: None,
        }];
        assert_eq!(
            to_library_spelling(&unc, Path::new(r"\\?\UNC\nas\music\A\01.flac")),
            Some(PathBuf::from(r"\\nas\music\A\01.flac"))
        );
        let drive = [NetworkLibrary {
            name: "D".into(),
            root: r"D:\Music".into(),
            canonical_root: None,
        }];
        assert_eq!(
            to_library_spelling(&drive, Path::new(r"\\?\D:\Music\A\01.flac")),
            Some(PathBuf::from(r"D:\Music\A\01.flac"))
        );
        // A mapped drive canonicalizes to its UNC path.
        let lib = NetworkLibrary {
            name: "NAS".into(),
            root: r"Z:\Music".into(),
            canonical_root: Some(r"\\?\UNC\nas\music".into()),
        };
        assert!(lib.contains(Path::new(r"\\?\UNC\nas\music\A\01.flac")));
        assert_eq!(
            to_library_spelling(&[lib], Path::new(r"\\?\UNC\nas\music\A\01.flac")),
            Some(PathBuf::from(r"Z:\Music\A\01.flac"))
        );
    }

    #[test]
    fn the_canonical_root_matches_and_is_respelled_to_the_picked_root() {
        let lib = NetworkLibrary {
            name: "NAS".into(),
            root: abs("/home/me/nas").to_string_lossy().into_owned(),
            canonical_root: Some(abs("/mnt/nas").to_string_lossy().into_owned()),
        };
        let via_link = abs("/mnt/nas/A/01.flac");
        assert!(lib.contains(&via_link));
        assert!(lib.contains(&abs("/home/me/nas/A/01.flac")));
        assert!(!lib.contains(&abs("/mnt/other/01.flac")));

        let libs = [lib];
        assert_eq!(
            to_library_spelling(&libs, &via_link),
            Some(abs("/home/me/nas/A/01.flac"))
        );
        assert_eq!(to_library_spelling(&libs, &abs("/mnt/other/x.flac")), None);
    }

    #[tokio::test]
    async fn concurrent_adds_keep_every_registration() {
        let (_d, db) = tmp_db().await;
        let engine = std::sync::Arc::clone(&db.engine);
        let tasks: Vec<_> = (0..8)
            .map(|i| {
                let engine = std::sync::Arc::clone(&engine);
                tokio::spawn(async move {
                    add(&engine, None, &abs(&format!("/mnt/share{i}")))
                        .await
                        .unwrap();
                })
            })
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(list(&engine).await.unwrap().len(), 8);
    }
}

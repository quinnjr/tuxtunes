//! Network library Tauri commands: register a folder on a mounted NAS
//! share, scan it in place, report whether it is reachable, and remove
//! it. See [`crate::library::network`].

use crate::db::tracks;
use crate::library::ingest::{self, AddFolderSummary};
use crate::library::network::{self, Availability, NetworkLibrary};
use crate::runtime::AppState;
use prax_sqlite::raw::SqliteRawEngine;
use std::path::Path;

/// Event: how far an add or rescan has got.
pub const SCAN_PROGRESS: &str = "network:scan-progress";

/// Payload of [`SCAN_PROGRESS`]: `current` of `total` audio files
/// looked at under the library at `root`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanProgress {
    pub root: String,
    pub current: u64,
    pub total: u64,
}

/// Bound on reading one file's tags during a scan. A tag read over SMB
/// takes milliseconds; anything near this is a share that has hung.
const SCAN_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A registered library with its current state, for the settings list.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkLibraryStatus {
    pub name: String,
    pub root: String,
    pub availability: Availability,
    pub track_count: i64,
}

/// Every registered network library with its availability and track
/// count. The roots are probed concurrently, so one hung share costs
/// one probe timeout, not one per library.
pub async fn list_statuses(engine: &SqliteRawEngine) -> Result<Vec<NetworkLibraryStatus>, String> {
    let libs = network::list(engine).await.map_err(|e| e.to_string())?;
    let probes: Vec<_> = libs
        .iter()
        .map(|l| {
            let root = std::path::PathBuf::from(&l.root);
            tokio::spawn(async move { network::probe(&root).await })
        })
        .collect();
    let mut out = Vec::with_capacity(libs.len());
    for (lib, probe) in libs.into_iter().zip(probes) {
        let availability = probe.await.unwrap_or(Availability::NotResponding);
        let track_count = tracks::count_under_root(engine, &lib.root)
            .await
            .unwrap_or_else(|e| {
                log::warn!("network library {:?}: track count failed: {e}", lib.name);
                0
            });
        out.push(NetworkLibraryStatus {
            name: lib.name,
            root: lib.root,
            availability,
            track_count,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn list_network_libraries(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<NetworkLibraryStatus>, String> {
    list_statuses(&state.db.engine).await
}

/// Scan a library's folder and add every audio file not already in the
/// library, in place. Refuses when the share is not reachable, so an
/// unmounted mount point is not mistaken for an empty library.
pub async fn scan(
    engine: &SqliteRawEngine,
    lib: &NetworkLibrary,
    on_progress: impl FnMut(u64, u64),
) -> Result<AddFolderSummary, String> {
    match network::probe(Path::new(&lib.root)).await {
        Availability::Online => {}
        Availability::Offline => {
            return Err(format!(
                "“{}” is offline or empty. Make sure the share is mounted at {}.",
                lib.name, lib.root
            ));
        }
        Availability::NotResponding => {
            return Err(format!(
                "“{}” is not responding. Check the connection to the NAS.",
                lib.name
            ));
        }
    }
    let opts = ingest::FolderScan {
        probe_timeout: Some(SCAN_PROBE_TIMEOUT),
        max_consecutive_timeouts: 3,
    };
    let mut summary = ingest::add_folder_with(engine, Path::new(&lib.root), &opts, on_progress)
        .await
        .map_err(|e| match e {
            ingest::IngestError::Timeout(what) => format!(
                "“{}” stopped responding while scanning {what}. Check the connection to the NAS, then Rescan to pick up the rest.",
                lib.name
            ),
            other => other.to_string(),
        })?;
    // Network tracks are never queued for copy-on-add; the list exists
    // only for callers that copy.
    summary.added_tracks.clear();
    Ok(summary)
}

/// Register `root` as a network library and scan it. The library stays
/// registered even when the scan fails, so the user can mount the share
/// and press Rescan rather than adding it again.
pub async fn add_and_scan(
    engine: &SqliteRawEngine,
    name: Option<&str>,
    root: &str,
    on_progress: impl FnMut(u64, u64),
) -> Result<AddFolderSummary, String> {
    let lib = network::add(engine, name, Path::new(root))
        .await
        .map_err(|e| e.to_string())?;
    scan(engine, &lib, on_progress).await
}

/// Emits `network:scan-progress` for the library at `root`.
fn progress_emitter<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    root: String,
) -> impl FnMut(u64, u64) {
    move |current, total| {
        let _ = tauri::Emitter::emit(
            &app,
            SCAN_PROGRESS,
            ScanProgress {
                root: root.clone(),
                current,
                total,
            },
        );
    }
}

#[tauri::command]
pub async fn add_network_library(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    name: Option<String>,
    root: String,
) -> Result<AddFolderSummary, String> {
    let progress = progress_emitter(app, root.clone());
    add_and_scan(&state.db.engine, name.as_deref(), &root, progress).await
}

/// Pick up files added on the NAS since the last scan.
#[tauri::command]
pub async fn rescan_network_library(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    root: String,
) -> Result<AddFolderSummary, String> {
    let engine = &state.db.engine;
    let libs = network::list(engine).await.map_err(|e| e.to_string())?;
    let lib = libs
        .into_iter()
        .find(|l| network::same_root(&l.root, &root))
        .ok_or_else(|| network::NetworkError::NotFound(root.clone()).to_string())?;
    // Keyed by the root the UI sent, which is what it matches on.
    scan(engine, &lib, progress_emitter(app, root)).await
}

/// Every registered root, in both spellings, without probing anything:
/// the player uses it to step past the rest of a share once one of its
/// tracks reports the share unreachable.
#[tauri::command]
pub async fn network_library_roots(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let libs = network::list(&state.db.engine)
        .await
        .map_err(|e| e.to_string())?;
    Ok(libs
        .into_iter()
        .flat_map(|l| std::iter::once(l.root).chain(l.canonical_root))
        .collect())
}

/// Unregister a library. Its tracks stay in the library.
#[tauri::command]
pub async fn remove_network_library(
    state: tauri::State<'_, AppState>,
    root: String,
) -> Result<(), String> {
    network::remove(&state.db.engine, &root)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn add_scans_in_place_and_reports_status() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        let share = dir.path().join("share");
        std::fs::create_dir_all(share.join("Artist")).unwrap();
        crate::library::test_support::write_taggable_wav(&share.join("Artist").join("01.wav"));

        let summary = add_and_scan(&db.engine, Some("NAS"), &share.to_string_lossy(), |_, _| {})
            .await
            .unwrap();
        assert_eq!(summary.added, 1);
        assert!(summary.added_tracks.is_empty());

        // In place: the row points into the share.
        let path: String = db
            .engine
            .raw_sql_scalar("SELECT file_path FROM tracks LIMIT 1", &[])
            .await
            .unwrap();
        assert!(network::is_under(&share, Path::new(&path)), "{path}");

        let statuses = list_statuses(&db.engine).await.unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].name, "NAS");
        assert_eq!(statuses[0].availability, Availability::Online);
        assert_eq!(statuses[0].track_count, 1);

        // A second scan finds nothing new.
        let again = scan(
            &db.engine,
            &network::list(&db.engine).await.unwrap()[0],
            |_, _| {},
        )
        .await
        .unwrap();
        assert_eq!((again.added, again.skipped), (0, 1));
    }

    #[tokio::test]
    async fn scanning_an_offline_share_is_refused_but_it_stays_registered() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        let mount_point = dir.path().join("mnt");
        std::fs::create_dir(&mount_point).unwrap();

        let err = add_and_scan(&db.engine, None, &mount_point.to_string_lossy(), |_, _| {})
            .await
            .unwrap_err();
        assert!(err.contains("offline"), "{err}");
        assert_eq!(network::list(&db.engine).await.unwrap().len(), 1);
    }
}

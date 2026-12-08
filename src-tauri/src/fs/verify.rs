//! "Verify Library" walk. Re-hashes every managed track, flags
//! mismatches as `missing_source`, refreshes `verified_at` for all.
//!
//! Tracks in a network library are handled differently (see
//! [`crate::library::network`]): while their share is offline they are
//! skipped and counted, never flagged; while it is online they get a
//! presence check rather than a re-hash, so Verify does not read the
//! whole NAS back over the network.

use crate::db::tracks::{self, TrackRow};
use crate::fs::events::{VERIFY_COMPLETE, VERIFY_PROGRESS, VerifyComplete, VerifyProgress};
use crate::fs::hash;
use crate::library::network::{self, Availability, NetworkLibrary, Presence};
use prax_sqlite::raw::SqliteRawEngine;
use std::collections::HashMap;
use std::path::Path;
use tauri::{AppHandle, Emitter, Runtime};

const PAGE: i64 = 500;

#[derive(Debug, Default, Clone, Copy)]
pub struct VerifyStats {
    pub total: u64,
    pub verified: u64,
    pub missing: u64,
    pub mismatched: u64,
    /// Entries whose ` N`-suffixed file was gone but whose base file
    /// existed and was unclaimed, now pointed at that file.
    pub relinked: u64,
    /// Network-library tracks skipped because their share was offline
    /// or not responding. Left exactly as they were.
    pub offline: u64,
}

/// Per-pass view of the network libraries: the list, and each root's
/// availability, probed once the first time a track needs it.
struct NetworkView {
    libs: Vec<NetworkLibrary>,
    availability: HashMap<String, Availability>,
}

impl NetworkView {
    async fn availability(&mut self, lib: &NetworkLibrary) -> Availability {
        if let Some(a) = self.availability.get(&lib.root) {
            return *a;
        }
        let a = network::probe(Path::new(&lib.root)).await;
        if a != Availability::Online {
            log::info!(
                "verify: network library {:?} is {a:?}; skipping its tracks",
                lib.name
            );
        }
        self.availability.insert(lib.root.clone(), a);
        a
    }
}

pub async fn verify_all<R: Runtime>(
    engine: &SqliteRawEngine,
    app: &AppHandle<R>,
) -> Result<VerifyStats, anyhow::Error> {
    let total: i64 = engine
        .raw_sql_scalar("SELECT COUNT(*) FROM tracks", &[])
        .await?;
    let total = total.max(0) as u64;

    let mut stats = VerifyStats {
        total,
        ..Default::default()
    };
    let mut net = NetworkView {
        libs: network::list(engine).await?,
        availability: HashMap::new(),
    };
    let mut offset = 0i64;
    loop {
        let batch = tracks::list(engine, PAGE, offset, &Default::default(), None).await?;
        if batch.is_empty() {
            break;
        }
        for (i, row) in batch.iter().enumerate() {
            let seen = (offset as u64) + (i as u64);
            if seen.is_multiple_of(50) {
                let _ = app.emit(
                    VERIFY_PROGRESS,
                    VerifyProgress {
                        current: seen,
                        total,
                    },
                );
            }
            let lib = network::find(&net.libs, Path::new(&row.file_path)).cloned();
            match lib {
                Some(lib) => verify_network_one(engine, row, &lib, &mut net, &mut stats).await?,
                None => verify_one(engine, row, &mut stats).await?,
            }
        }
        offset += batch.len() as i64;
    }

    let _ = app.emit(
        VERIFY_COMPLETE,
        VerifyComplete {
            total: stats.total,
            verified: stats.verified,
            missing: stats.missing,
            mismatched: stats.mismatched,
            relinked: stats.relinked,
            offline: stats.offline,
        },
    );
    Ok(stats)
}

/// Verify a track inside a network library: skip it while the share
/// is down, otherwise confirm the file is there. A track found again
/// after an outage (or flagged before its library was registered) is
/// marked healthy.
async fn verify_network_one(
    engine: &SqliteRawEngine,
    row: &TrackRow,
    lib: &NetworkLibrary,
    net: &mut NetworkView,
    stats: &mut VerifyStats,
) -> Result<(), anyhow::Error> {
    if net.availability(lib).await != Availability::Online {
        stats.offline += 1;
        return Ok(());
    }
    match network::presence(Path::new(&row.file_path), network::FILE_TIMEOUT).await {
        Presence::Present => {
            tracks::mark_present(engine, row.id).await?;
            stats.verified += 1;
        }
        Presence::Missing => {
            tracks::mark_missing_source(engine, row.id).await?;
            stats.missing += 1;
        }
        // The share answered the probe but not this file: most likely
        // it dropped mid-pass. Treat the rest of it as offline rather
        // than timing out once per remaining track.
        Presence::Unknown => {
            net.availability
                .insert(lib.root.clone(), Availability::NotResponding);
            stats.offline += 1;
        }
    }
    Ok(())
}

async fn verify_one(
    engine: &SqliteRawEngine,
    row: &TrackRow,
    stats: &mut VerifyStats,
) -> Result<(), anyhow::Error> {
    let mut path = Path::new(&row.file_path).to_path_buf();
    if !path.exists() {
        // iTunes collision-suffix entry whose base file survived? Take
        // it over unless another row already owns that file (then the
        // sync's dedup pass is the right place to merge the two).
        // `dedupe_suffix_candidate` matches on filename shape alone, so
        // confirm the candidate actually holds this recording before
        // repointing the row at it (and clearing its hash).
        let candidate = match crate::fs::relink::dedupe_suffix_candidate(&path) {
            Some(base) => {
                let expected = row.duration_ms;
                tokio::task::spawn_blocking({
                    let base = base.clone();
                    move || crate::fs::relink::candidate_matches(&base, Some(expected), None)
                })
                .await?
                .then_some(base)
            }
            None => None,
        };
        match candidate {
            Some(base) if !tracks::path_in_use(engine, &base.to_string_lossy()).await? => {
                tracks::relink_file_path(engine, row.id, &base.to_string_lossy()).await?;
                stats.relinked += 1;
                path = base;
            }
            _ => {
                tracks::mark_missing_source(engine, row.id).await?;
                stats.missing += 1;
                return Ok(());
            }
        }
    }
    let path = path.as_path();
    let fresh = match tokio::task::spawn_blocking({
        let p = path.to_path_buf();
        move || hash::hash_file(&p)
    })
    .await?
    {
        Ok(h) => h,
        Err(_) => {
            tracks::mark_missing_source(engine, row.id).await?;
            stats.missing += 1;
            return Ok(());
        }
    };
    let fresh_hex = hash::hash_hex(fresh);

    // A stored hash that doesn't match fresh content = file was modified
    // out-of-band. Every other case (matching hash, no prior hash) is a
    // successful verify.
    let mismatch = row
        .file_hash
        .as_deref()
        .is_some_and(|stored| stored != fresh_hex);
    if mismatch {
        tracks::mark_missing_source(engine, row.id).await?;
        stats.mismatched += 1;
    } else {
        tracks::set_file_hash(engine, row.id, &fresh_hex).await?;
        stats.verified += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use prax_query::filter::FilterValue as FV;

    async fn insert(engine: &SqliteRawEngine, title: &str, path: &Path) -> i64 {
        engine
            .raw_sql_scalar(
                "INSERT INTO tracks (title, duration_ms, size_bytes, file_path, playlist_ids) \
                 VALUES (?, 1000, 0, ?, '[]') RETURNING id",
                &[
                    FV::String(title.to_string()),
                    FV::String(path.to_string_lossy().into_owned()),
                ],
            )
            .await
            .unwrap()
    }

    /// 44-byte header + 400 silent 8-bit mono samples at 8 kHz = 50 ms,
    /// close enough to the 1000 ms the test rows claim for
    /// `relink::candidate_matches` to accept it.
    fn write_wav(path: &Path, marker: u8) {
        const SAMPLES: u32 = 400;
        let mut bytes = Vec::with_capacity(44 + SAMPLES as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + SAMPLES).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&SAMPLES.to_le_bytes());
        bytes.extend(std::iter::repeat_n(marker, SAMPLES as usize));
        std::fs::write(path, &bytes).unwrap();
    }

    async fn row(engine: &SqliteRawEngine, id: i64) -> (String, String) {
        let t = tracks::get(engine, id).await.unwrap();
        (t.file_path, t.import_status)
    }

    #[tokio::test]
    async fn verify_relinks_suffixed_entry_when_base_is_free_and_marks_missing_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        let app = tauri::test::mock_app();

        // Base file exists, only the " 4" entry references it → relink.
        let base_a = dir.path().join("01 Song.wav");
        write_wav(&base_a, 0x80);
        let relink_id = insert(&db.engine, "relink", &dir.path().join("01 Song 4.wav")).await;

        // Base file exists but its own row is present → the suffixed
        // row stays missing (sync merges those).
        let base_b = dir.path().join("02 Other.wav");
        write_wav(&base_b, 0x40);
        let owner_id = insert(&db.engine, "owner", &base_b).await;
        let dupe_id = insert(&db.engine, "dupe", &dir.path().join("02 Other 2.wav")).await;

        // Plain missing file.
        let gone_id = insert(&db.engine, "gone", &dir.path().join("03 Gone.wav")).await;

        let stats = verify_all(&db.engine, app.handle()).await.unwrap();
        assert_eq!(stats.total, 4);
        assert_eq!(stats.relinked, 1);
        assert_eq!(stats.missing, 2);
        assert_eq!(stats.verified, 2, "owner + relinked row both hash clean");

        let (p, st) = row(&db.engine, relink_id).await;
        assert_eq!(Path::new(&p), base_a.as_path());
        assert_eq!(st, "ok");
        assert_eq!(row(&db.engine, owner_id).await.1, "ok");
        assert_eq!(row(&db.engine, dupe_id).await.1, "missing_source");
        assert_eq!(row(&db.engine, gone_id).await.1, "missing_source");
    }

    #[tokio::test]
    async fn verify_refuses_to_relink_a_candidate_of_a_different_length() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        let app = tauri::test::mock_app();

        // "Sum 41.wav" is a title, not a collision suffix — the 50 ms
        // "Sum.wav" next to it is a different recording entirely.
        let unrelated = dir.path().join("Sum.wav");
        write_wav(&unrelated, 0x80);
        let id = db
            .engine
            .raw_sql_scalar::<i64>(
                "INSERT INTO tracks (title, duration_ms, size_bytes, file_path, playlist_ids) \
                 VALUES ('Fat Lip', 178000, 0, ?, '[]') RETURNING id",
                &[FV::String(
                    dir.path().join("Sum 41.wav").to_string_lossy().into_owned(),
                )],
            )
            .await
            .unwrap();

        let stats = verify_all(&db.engine, app.handle()).await.unwrap();
        assert_eq!(stats.relinked, 0, "duration mismatch must block the relink");
        assert_eq!(stats.missing, 1);
        let (p, st) = row(&db.engine, id).await;
        assert_eq!(st, "missing_source");
        assert!(p.ends_with("Sum 41.wav"), "path left alone: {p}");
    }

    #[tokio::test]
    async fn network_tracks_are_skipped_while_offline_and_checked_for_presence_when_online() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        let app = tauri::test::mock_app();

        // An empty mount point: the share is not mounted.
        let share = dir.path().join("nas");
        std::fs::create_dir(&share).unwrap();
        crate::library::network::add(&db.engine, Some("NAS"), &share)
            .await
            .unwrap();
        let here = share.join("01 Here.wav");
        let gone = share.join("02 Gone.wav");
        let here_id = insert(&db.engine, "here", &here).await;
        let gone_id = insert(&db.engine, "gone", &gone).await;
        // Flagged during an earlier outage, before this fix.
        tracks::mark_missing_source(&db.engine, here_id).await.unwrap();

        let stats = verify_all(&db.engine, app.handle()).await.unwrap();
        assert_eq!(stats.offline, 2);
        assert_eq!((stats.missing, stats.verified), (0, 0));
        assert_eq!(row(&db.engine, gone_id).await.1, "ok", "offline is not missing");

        // The share comes back: presence decides, nothing is hashed.
        write_wav(&here, 0x80);
        let stats = verify_all(&db.engine, app.handle()).await.unwrap();
        assert_eq!(stats.offline, 0);
        assert_eq!(stats.verified, 1);
        assert_eq!(stats.missing, 1);
        assert_eq!(row(&db.engine, here_id).await.1, "ok", "restored after the outage");
        assert!(tracks::get(&db.engine, here_id).await.unwrap().file_hash.is_none());
        assert_eq!(row(&db.engine, gone_id).await.1, "missing_source");
    }

}

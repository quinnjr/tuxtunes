//! Copy-on-add / copy-on-sync worker.
//!
//! Per-file flow:
//!   1. Hash source for verification.
//!   2. Render target path from `organize_scheme` + track row.
//!   3. If the source already *is* that path, skip to step 7.
//!   4. Resolve filename collisions (suffix mode), against both the
//!      filesystem and the `file_path` column.
//!   5. Copy source → target, then re-hash it and verify the match
//!      (delete + error otherwise).
//!   6. Extract artwork alongside.
//!   7. Write `file_path`, `original_path`, `file_hash`, `artwork_path`
//!      to the DB — removing the copy again if the row is gone.
//!
//! Every failure emits `fs:ingest-failed`. Only one whose source has
//! also vanished marks `import_status = 'missing_source'`: a copy that
//! failed on its own (a full or read-only library root) leaves a row
//! that still plays from where it is.

use crate::db::preferences;
use crate::db::tracks::{self, TrackRow};
use crate::fs::artwork;
use crate::fs::events::{INGEST_COMPLETE, INGEST_FAILED, IngestComplete, IngestFailed};
use crate::fs::hash;
use crate::fs::path::{self, TrackFields, render};
use prax_sqlite::raw::SqliteRawEngine;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};
use tokio::sync::mpsc;

#[derive(Debug)]
pub enum IngestCommand {
    CopyForTrack {
        track_id: i64,
        source_path: PathBuf,
    },
    /// Bring the whole library to its `organize_scheme` paths. Queued
    /// here rather than on a worker of its own so it cannot race the
    /// copy-on-add work it shares the `tracks` table with.
    ConsolidateAll,
    /// Trash the source files that copying left behind. Same queue,
    /// same reason: it must not run while a copy is still in flight.
    ReclaimOriginals,
}

pub struct IngestWorker {
    pub tx: mpsc::UnboundedSender<IngestCommand>,
    _task: tokio::task::JoinHandle<()>,
}

impl IngestWorker {
    pub fn spawn<R: Runtime>(engine: Arc<SqliteRawEngine>, app: AppHandle<R>) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<IngestCommand>();
        let task = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    IngestCommand::CopyForTrack {
                        track_id,
                        source_path,
                    } => {
                        if let Err(e) = ingest_one(&engine, &app, track_id, &source_path).await {
                            log::warn!(
                                "ingest failed for track {track_id} ({}): {e}",
                                source_path.display()
                            );
                            let _ = app.emit(
                                INGEST_FAILED,
                                IngestFailed {
                                    track_id,
                                    source_path: source_path.display().to_string(),
                                    error: e.to_string(),
                                },
                            );
                            // Only a source that is actually gone makes
                            // the track unplayable. A copy that failed
                            // for any other reason (full disk, a
                            // read-only library root) leaves the row
                            // pointing at a file that still plays
                            // fine — marking it missing would grey it
                            // out and drop it from auto-advance.
                            if !source_path.exists() {
                                let _ = tracks::mark_missing_source(&engine, track_id).await;
                            }
                        }
                    }
                    IngestCommand::ReclaimOriginals => {
                        if let Err(e) = crate::fs::reclaim::reclaim_all(&engine, &app).await {
                            log::warn!("reclaim originals failed: {e}");
                        }
                    }
                    IngestCommand::ConsolidateAll => {
                        if let Err(e) = crate::fs::consolidate::consolidate_all(&engine, &app).await
                        {
                            // consolidate_all only bails on a failure
                            // that would make the rest meaningless (the
                            // preference read, the row query); per-track
                            // problems are counted in its stats.
                            log::warn!("consolidate library failed: {e}");
                        }
                    }
                }
            }
        });
        Self { tx, _task: task }
    }
}

/// Where a track's file landed after the managed copy.
#[derive(Debug, Clone)]
pub struct IngestLanded {
    pub managed_path: PathBuf,
    pub artwork_path: Option<PathBuf>,
}

/// Copy a freshly added track under the library root and point its row
/// at the copy — the worker-free half of `ingest_one`. Headless
/// callers (`tuxtunes-cli import`) use this directly; the GUI worker
/// wraps it with its event emits so both paths share one copy.
pub async fn ingest_one_headless(
    engine: &SqliteRawEngine,
    track_id: i64,
    source_path: &std::path::Path,
) -> anyhow::Result<IngestLanded> {
    // Per-track progress emits are intentionally omitted — the
    // fs:ingest-complete event fires once per track and carries the
    // managed path, so the UI can track progress without the IPC
    // overhead of per-stage chatter (~150K events on a 51K-track sync).

    // A track on a network library plays where it is: copying it in
    // would duplicate the NAS onto local disk, and even hashing it would
    // read every byte back over the wire. Report it as already in place.
    if crate::library::network::library_for(engine, source_path)
        .await
        .is_some()
    {
        return Ok(IngestLanded {
            managed_path: source_path.to_path_buf(),
            artwork_path: None,
        });
    }

    let source_hash = tokio::task::spawn_blocking({
        let p = source_path.to_path_buf();
        move || hash::hash_file(&p)
    })
    .await??;

    let row: TrackRow = tracks::get(engine, track_id).await?;
    let root = preferences::get_library_root(engine).await?;
    let scheme = preferences::get_organize_scheme(engine).await?;

    let rel = render(&scheme, &TrackFields::from_track_row(&row, source_path))?;
    let ideal = root.join(&rel);

    // A file already sitting at the exact path the scheme asks for
    // needs no copy — copying would just write a `(2)` duplicate beside
    // it. Compared through `same_file` because the source comes from a
    // file picker and the root from a preference, so the two often
    // spell the same location differently (symlinked $HOME, `..`).
    // Anything else under the root — a drop folder, an unorganised
    // stash — is still copied into place, exactly like an outside file.
    let already_managed = path::same_file(&ideal, source_path);

    let (target_abs, target_hash) = if already_managed {
        (source_path.to_path_buf(), source_hash)
    } else {
        copy_into_library(engine, source_path, &ideal, source_hash).await?
    };

    let artwork_result = tokio::task::spawn_blocking({
        let p = target_abs.clone();
        move || artwork::extract_cover_alongside(&p)
    })
    .await?;
    // Non-audio files (tests use 1 KB of 0xAB) cause Lofty to bail;
    // treat as "no artwork" rather than failing the whole ingest.
    let artwork = artwork_result.unwrap_or(None);

    // The sidecar is written for the folder's sake (other players read
    // it, and `resolve_for_files` can pick it up later) but is NOT what
    // goes in `artwork_path`: the asset-protocol scope is pinned to
    // `$APPDATA/artwork/**`, so a path under the library root would 403
    // in the webview. That column belongs to `resolve_artwork_for_album`
    // and its cache; passing None below leaves whatever it resolved.

    // `original_path` records where a copied file came from. For a file
    // that was already in place there is no separate original, and
    // passing None leaves any value a previous sync recorded alone.
    let original = (!already_managed).then(|| source_path.display().to_string());

    let updated = tracks::set_file_paths(
        engine,
        track_id,
        &target_abs.display().to_string(),
        original.as_deref(),
        &hash::hash_hex(target_hash),
        None,
    )
    .await?;

    if updated == 0 {
        // The row was removed while the copy was in flight. Nothing
        // will ever reference the file we just wrote, so take it back
        // out rather than leaving litter under the managed root.
        if !already_managed {
            let _ = std::fs::remove_file(&target_abs);
        }
        anyhow::bail!("track {track_id} disappeared before its copy landed");
    }

    Ok(IngestLanded {
        managed_path: target_abs,
        artwork_path: artwork,
    })
}

pub(crate) async fn ingest_one<R: Runtime>(
    engine: &SqliteRawEngine,
    app: &AppHandle<R>,
    track_id: i64,
    source_path: &std::path::Path,
) -> anyhow::Result<()> {
    let landed = ingest_one_headless(engine, track_id, source_path).await?;
    let _ = app.emit(
        INGEST_COMPLETE,
        IngestComplete::from_landed(track_id, &landed),
    );
    Ok(())
}

/// Copy `source_path` to the first free name at or beside `ideal`,
/// verify the bytes landed intact, and return the final path with its
/// hash. Any failure after the copy starts removes the partial target.
async fn copy_into_library(
    engine: &SqliteRawEngine,
    source_path: &std::path::Path,
    ideal: &std::path::Path,
    source_hash: u64,
) -> anyhow::Result<(PathBuf, u64)> {
    let target_abs = free_target(engine, ideal, &Default::default()).await?;

    if let Some(parent) = target_abs.parent() {
        let parent = parent.to_path_buf();
        tokio::task::spawn_blocking(move || std::fs::create_dir_all(parent)).await??;
    }

    let copied = tokio::task::spawn_blocking({
        let src = source_path.to_path_buf();
        let dst = target_abs.clone();
        move || std::fs::copy(&src, &dst)
    })
    .await?;
    if let Err(e) = copied {
        // std::fs::copy leaves whatever it managed to write behind — a
        // truncated file no row will ever own, holding the name a retry
        // wants.
        let _ = std::fs::remove_file(&target_abs);
        return Err(e.into());
    }

    // std::fs::copy carries the source's mode across, so a file from a
    // read-only mount would land unwritable and every later tag edit
    // would fail. The managed copy is ours to rewrite.
    make_owner_writable(&target_abs);

    let target_hash = tokio::task::spawn_blocking({
        let p = target_abs.clone();
        move || hash::hash_file(&p)
    })
    .await??;
    if target_hash != source_hash {
        // The source may simply have changed under us mid-copy (a tag
        // edit on a track whose copy is still queued). Re-read it: if
        // it now matches what we wrote, the copy is a faithful snapshot
        // and only the pre-copy hash was stale.
        let recheck = tokio::task::spawn_blocking({
            let p = source_path.to_path_buf();
            move || hash::hash_file(&p)
        })
        .await?;
        if recheck.ok() != Some(target_hash) {
            let _ = std::fs::remove_file(&target_abs);
            anyhow::bail!("copy hash mismatch — target deleted");
        }
    }

    Ok((target_abs, target_hash))
}

/// First candidate name at or beside `ideal` that is free on disk, in
/// the `tracks` table, and not in `also_taken` (names a caller has
/// already promised to other files in the same batch but not written
/// yet). `file_path` is UNIQUE, so a name another row still claims —
/// typically one whose file the user deleted behind the app's back —
/// would fail the write *after* the copy landed.
pub(crate) async fn free_target(
    engine: &SqliteRawEngine,
    ideal: &std::path::Path,
    also_taken: &std::collections::HashSet<PathBuf>,
) -> anyhow::Result<PathBuf> {
    for n in 0..=path::COLLISION_ATTEMPTS {
        let cand = path::collision_candidate(ideal, n);
        if !also_taken.contains(&cand)
            && !cand.exists()
            && !tracks::path_in_use(engine, &cand.display().to_string()).await?
        {
            return Ok(cand);
        }
    }
    Ok(path::collision_candidate(
        ideal,
        path::COLLISION_ATTEMPTS + 1,
    ))
}

/// Add the owner-write bit if it is missing. Best-effort: a filesystem
/// without Unix permissions (or a failed chmod) is not worth failing an
/// otherwise good copy over.
fn make_owner_writable(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let mut perms = meta.permissions();
        let mode = perms.mode();
        if mode & 0o200 == 0 {
            perms.set_mode(mode | 0o200);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    #[cfg(not(unix))]
    {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    /// A tiny synthetic WAV that lofty will happily parse.
    fn write_minimal_wav(path: &std::path::Path) {
        let header: &[u8] = &[
            b'R', b'I', b'F', b'F', 0x25, 0x00, 0x00, 0x00, // chunk size 37
            b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 0x10, 0x00, 0x00,
            0x00, // subchunk1 size 16
            0x01, 0x00, // PCM
            0x01, 0x00, // mono
            0x40, 0x1f, 0x00, 0x00, // 8000 Hz
            0x40, 0x1f, 0x00, 0x00, // byte rate
            0x01, 0x00, // block align
            0x08, 0x00, // bits/sample
            b'd', b'a', b't', b'a', 0x01, 0x00, 0x00, 0x00, // data size 1
            0x80, // one silent sample
        ];
        std::fs::write(path, header).unwrap();
    }

    #[tokio::test]
    async fn ingest_one_headless_copies_file_under_library_root() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("t.db")).await.unwrap();
        let root = tmp.path().join("managed");
        crate::db::preferences::set_library_root(&db.engine, &root)
            .await
            .unwrap();

        let src_dir = tmp.path().join("incoming");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("a_track.wav");
        write_minimal_wav(&src);

        let id = crate::library::ingest::probe_and_add(&db.engine, &src)
            .await
            .unwrap();
        let landed = ingest_one_headless(&db.engine, id, &src).await.unwrap();

        assert!(landed.managed_path.starts_with(&root));
        assert!(landed.managed_path.is_file());
        // The source is left behind; reclaiming it is a separate step.
        assert!(src.is_file());

        let row = crate::db::tracks::get(&db.engine, id).await.unwrap();
        assert_eq!(row.file_path, landed.managed_path.display().to_string());
        assert_eq!(row.import_status, "ok");
        assert!(row.file_hash.is_some());
    }

    #[tokio::test]
    async fn ingest_one_headless_leaves_network_library_tracks_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("t.db")).await.unwrap();
        let root = tmp.path().join("managed");
        crate::db::preferences::set_library_root(&db.engine, &root)
            .await
            .unwrap();
        let share = tmp.path().join("nas");
        std::fs::create_dir_all(&share).unwrap();
        crate::library::network::add(&db.engine, None, &share)
            .await
            .unwrap();
        let src = share.join("a_track.wav");
        write_minimal_wav(&src);

        let id = crate::library::ingest::probe_and_add(&db.engine, &src)
            .await
            .unwrap();
        let landed = ingest_one_headless(&db.engine, id, &src).await.unwrap();

        assert_eq!(landed.managed_path, src);
        assert!(!root.exists(), "nothing copied into the managed folder");
        let row = crate::db::tracks::get(&db.engine, id).await.unwrap();
        assert_eq!(row.file_path, src.display().to_string());
        assert!(row.file_hash.is_none(), "not read back over the network");
    }

}

//! Native MTP on Windows, through Windows Portable Devices (WPD) via the
//! `mtp-windows` crate.
//!
//! WPD addresses objects by id, not path, so this transport keeps a
//! path → object-id cache and fills it by walking folders on demand.
//! One TuxTunes device row is one *storage* on one physical device
//! (internal memory and an SD card are separate rows), and the
//! transport's `/` is that storage's root.
//!
//! COM: the engine calls transports from tokio's blocking pool, so
//! every entry point first makes sure its thread has joined the
//! multithreaded apartment (see [`ensure_com`]). The device itself is
//! opened through WPD's free-threaded client, which is what makes using
//! it from whichever pool thread picks up the next call sound.

use super::{
    Capabilities, DevicePath, DeviceTransport, FilesystemKind, ObjectId, ObjectStat, StorageInfo,
    TransportError,
};
use mtp_windows::wpd;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};

/// `devices.kind` for rows this transport serves.
pub const KIND: &str = "wpd";

const KEY_PREFIX: &str = "wpd:";

/// Join this thread to the COM multithreaded apartment, once.
///
/// The guard lives in a thread-local, so the matching `CoUninitialize`
/// runs when the pool retires the thread.
fn ensure_com() -> Result<(), TransportError> {
    thread_local! {
        static COM: Result<wpd::Com, String> =
            wpd::Com::init().map_err(|e| format!("{e:#}"));
    }
    COM.with(|c| {
        c.as_ref()
            .map(|_| ())
            .map_err(|e| TransportError::Other(anyhow::anyhow!("initialising COM: {e}")))
    })
}

/// Where a device row lives: the device's serial (or, without one, its
/// PnP id) and the storage's persistent id, both stable across
/// reconnects and USB ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locator {
    pub device: String,
    pub storage: String,
}

impl Locator {
    pub fn key(&self) -> String {
        format!("{KEY_PREFIX}{}|{}", self.device, self.storage)
    }

    pub fn parse(key: &str) -> Option<Self> {
        let (device, storage) = key.strip_prefix(KEY_PREFIX)?.split_once('|')?;
        (!device.is_empty() && !storage.is_empty()).then(|| Self {
            device: device.to_string(),
            storage: storage.to_string(),
        })
    }
}

/// One storage on a connected MTP device, as found by [`discover`].
#[derive(Debug, Clone)]
pub struct Discovered {
    pub locator: Locator,
    /// "FiiO M11", or "Pixel 8 (SD card)" when the device has several
    /// storages.
    pub name: String,
    /// No serial number: the key falls back to the PnP id, which can
    /// change with the USB port, so it cannot be trusted as identity.
    pub key_is_weak: bool,
}

/// A device's identity for keys: its serial, else its PnP id.
fn device_identity(info: &wpd::DeviceInfo, dev: &wpd::Device) -> (String, bool) {
    match dev.serial_number() {
        Ok(s) if !s.trim().is_empty() => (s.trim().to_string(), false),
        _ => (info.id.clone(), true),
    }
}

/// Every storage of every connected MTP device. Devices that fail to
/// open (locked, mid-unplug) are skipped rather than failing the scan.
pub fn discover() -> Result<Vec<Discovered>, TransportError> {
    ensure_com()?;
    let mut out = Vec::new();
    for info in wpd::list_devices().map_err(map_err)? {
        let Ok(dev) = wpd::Device::open(&info.id) else {
            continue;
        };
        let (identity, weak) = device_identity(&info, &dev);
        let Ok(storages) = dev.storages() else {
            continue;
        };
        let several = storages.len() > 1;
        for storage in storages {
            let Ok(puid) = dev.persistent_id(&storage.id) else {
                continue;
            };
            let label = dev
                .storage_info(&storage.id)
                .ok()
                .and_then(|s| s.description)
                .unwrap_or_else(|| storage.name.clone());
            out.push(Discovered {
                locator: Locator {
                    device: identity.clone(),
                    storage: puid,
                },
                name: if several && !label.is_empty() {
                    format!("{} ({label})", info.name)
                } else {
                    info.name.clone()
                },
                key_is_weak: weak,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
enum Category {
    NotFound,
    NoSpace,
    Denied,
    Gone,
    Other,
}

/// What a WPD HRESULT means to the engine: the `HRESULT_FROM_WIN32`
/// and WPD/storage codes a device actually returns for each condition.
fn categorise(hr: u32) -> Category {
    match hr {
        0x8007_0002 | 0x8007_0003 | 0x8007_0490 => Category::NotFound,
        0x8007_0070 | 0x8003_0070 | 0x8007_0027 => Category::NoSpace,
        0x8007_0005 | 0x8007_0013 => Category::Denied,
        0x8007_048F // ERROR_DEVICE_NOT_CONNECTED
        | 0x8007_001F // ERROR_GEN_FAILURE: what an unplug mid-transfer reports
        | 0x8007_0015 // ERROR_NOT_READY
        | 0x8007_01B1 // ERROR_NO_SUCH_DEVICE
        | 0x8004_2002 // E_WPD_DEVICE_NOT_OPEN
        => Category::Gone,
        _ => Category::Other,
    }
}

/// Map a WPD failure onto the engine's categories by HRESULT.
fn map_err(e: anyhow::Error) -> TransportError {
    let category = wpd::hresult(&e).map_or(Category::Other, |h| categorise(h as u32));
    match category {
        Category::NotFound => TransportError::NotFound(format!("{e:#}")),
        Category::NoSpace => TransportError::NoSpace,
        Category::Denied => TransportError::PermissionDenied(format!("{e:#}")),
        Category::Gone => TransportError::Disconnected,
        Category::Other => TransportError::Other(e),
    }
}

/// Stream failures arrive as `io::Error`s wrapping the Windows error;
/// `wpd::hresult` sees through them.
fn map_io(e: std::io::Error) -> TransportError {
    map_err(anyhow::Error::from(e))
}

fn filesystem_kind(reported: Option<&str>) -> FilesystemKind {
    let Some(fs) = reported else {
        return FilesystemKind::Unknown;
    };
    let fs = fs.to_ascii_lowercase();
    if fs.contains("exfat") {
        FilesystemKind::ExFat
    } else if fs.contains("fat") {
        FilesystemKind::Fat32
    } else if fs.starts_with("ext") {
        FilesystemKind::Ext
    } else {
        FilesystemKind::Unknown
    }
}

struct Inner {
    dev: wpd::Device,
    storage: String,
    /// Device path → object id, for everything seen so far.
    ids: HashMap<String, String>,
}

impl Inner {
    /// The object at `path`, if it exists.
    fn find(&mut self, path: &DevicePath) -> Result<Option<wpd::ObjectInfo>, TransportError> {
        let Some(parent) = path.parent() else {
            return Ok(Some(wpd::ObjectInfo {
                id: self.storage.clone(),
                name: String::new(),
                is_folder: true,
                size: 0,
            }));
        };
        let name = path.file_name().unwrap_or_default().to_string();
        if let Some(id) = self.ids.get(path.as_str()).cloned() {
            match self.dev.info(&id) {
                Ok(info) if info.name.eq_ignore_ascii_case(&name) => return Ok(Some(info)),
                // Stale: deleted or replaced behind our back. Rescan.
                _ => self.forget(path),
            }
        }
        let Some(parent_info) = self.find(&parent)? else {
            return Ok(None);
        };
        if !parent_info.is_folder {
            return Ok(None);
        }
        let children = self.scan(&parent, &parent_info.id)?;
        // Exact first; then case-insensitively, as Explorer matches.
        Ok(children
            .iter()
            .find(|c| c.name == name)
            .or_else(|| children.iter().find(|c| c.name.eq_ignore_ascii_case(&name)))
            .cloned())
    }

    /// Children of folder `id` (at `dir`), recorded in the cache.
    fn scan(&mut self, dir: &DevicePath, id: &str) -> Result<Vec<wpd::ObjectInfo>, TransportError> {
        let mut out = Vec::new();
        for child in self.dev.children(id).map_err(map_err)? {
            let info = self.dev.info(&child).map_err(map_err)?;
            if info.name.is_empty() {
                continue;
            }
            self.ids
                .insert(dir.join(&info.name).as_str().to_string(), info.id.clone());
            out.push(info);
        }
        Ok(out)
    }

    /// Drop `path` and everything under it from the cache.
    fn forget(&mut self, path: &DevicePath) {
        let prefix = format!("{}/", path.as_str());
        self.ids
            .retain(|k, _| k != path.as_str() && !k.starts_with(&prefix));
    }

    fn require(&mut self, path: &DevicePath) -> Result<wpd::ObjectInfo, TransportError> {
        self.find(path)?
            .ok_or_else(|| TransportError::NotFound(path.as_str().to_string()))
    }
}

pub struct WpdTransport {
    inner: Arc<Mutex<Inner>>,
    caps: Capabilities,
}

impl WpdTransport {
    /// Open the device and storage a row's `device_key` names. Fails
    /// with [`TransportError::Disconnected`] when it is not attached.
    pub fn open(device_key: &str) -> Result<Self, TransportError> {
        ensure_com()?;
        let want = Locator::parse(device_key).ok_or_else(|| {
            TransportError::Other(anyhow::anyhow!("not a WPD device key: {device_key}"))
        })?;
        for info in wpd::list_devices().map_err(map_err)? {
            let Ok(dev) = wpd::Device::open(&info.id) else {
                continue;
            };
            if device_identity(&info, &dev).0 != want.device {
                continue;
            }
            for storage in dev.storages().map_err(map_err)? {
                if dev.persistent_id(&storage.id).ok().as_deref() != Some(&want.storage) {
                    continue;
                }
                let fs = dev
                    .storage_info(&storage.id)
                    .ok()
                    .and_then(|s| s.file_system);
                return Ok(Self {
                    caps: Capabilities {
                        // `.m3u8` files carry the playlists; native
                        // playlist objects need hardware to verify.
                        playlist_objects: false,
                        free_space: true,
                        // Not every MTP device accepts a rename, and a
                        // refused one would fail every upload. Writing in
                        // place is safe here: an upload that is never
                        // committed never becomes an object.
                        rename: false,
                        max_path_bytes: 255,
                        filesystem: filesystem_kind(fs.as_deref()),
                    },
                    inner: Arc::new(Mutex::new(Inner {
                        dev,
                        storage: storage.id,
                        ids: HashMap::new(),
                    })),
                });
            }
        }
        Err(TransportError::Disconnected)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, TransportError> {
        ensure_com()?;
        self.inner
            .lock()
            .map_err(|_| TransportError::Other(anyhow::anyhow!("WPD transport lock poisoned")))
    }
}

fn stat_of(path: &DevicePath, info: &wpd::ObjectInfo) -> ObjectStat {
    ObjectStat {
        path: path.clone(),
        object_id: ObjectId(info.id.clone()),
        is_dir: info.is_folder,
        size_bytes: if info.is_folder { 0 } else { info.size },
    }
}

impl DeviceTransport for WpdTransport {
    fn capabilities(&self) -> Capabilities {
        self.caps
    }

    fn list(&self, dir: &DevicePath) -> Result<Vec<ObjectStat>, TransportError> {
        let mut inner = self.lock()?;
        let Some(info) = inner.find(dir)? else {
            return Ok(Vec::new());
        };
        if !info.is_folder {
            return Ok(Vec::new());
        }
        Ok(inner
            .scan(dir, &info.id)?
            .iter()
            .map(|c| stat_of(&dir.join(&c.name), c))
            .collect())
    }

    fn stat(&self, path: &DevicePath) -> Result<Option<ObjectStat>, TransportError> {
        let mut inner = self.lock()?;
        Ok(inner.find(path)?.map(|info| stat_of(path, &info)))
    }

    fn mkdir_all(&self, dir: &DevicePath) -> Result<ObjectId, TransportError> {
        let mut inner = self.lock()?;
        let mut cursor = DevicePath::new("/");
        let mut id = inner.storage.clone();
        for segment in dir.as_str().split('/').filter(|s| !s.is_empty()) {
            let next = cursor.join(segment);
            id = match inner.find(&next)? {
                Some(info) if info.is_folder => info.id,
                Some(_) => {
                    return Err(TransportError::Other(anyhow::anyhow!(
                        "{} exists and is not a folder",
                        next.as_str()
                    )));
                }
                None => {
                    let new = inner.dev.create_folder(&id, segment).map_err(map_err)?;
                    inner.ids.insert(next.as_str().to_string(), new.clone());
                    new
                }
            };
            cursor = next;
        }
        Ok(ObjectId(id))
    }

    fn open_write(
        &self,
        path: &DevicePath,
        size_hint: u64,
    ) -> Result<Box<dyn Write + Send>, TransportError> {
        let mut inner = self.lock()?;
        let parent = path
            .parent()
            .ok_or_else(|| TransportError::NotFound("cannot write to the root".into()))?;
        let parent_info = match inner.find(&parent)? {
            Some(p) if p.is_folder => p,
            _ => return Err(TransportError::NotFound(parent.as_str().to_string())),
        };
        let name = path.file_name().unwrap_or_default().to_string();
        // MTP happily keeps two objects with one name. Replace, the way
        // a filesystem create would.
        if let Some(existing) = inner.find(path)? {
            if existing.is_folder {
                return Err(TransportError::Other(anyhow::anyhow!(
                    "{} is a folder",
                    path.as_str()
                )));
            }
            inner.dev.delete(&existing.id).map_err(map_err)?;
            inner.forget(path);
        }
        let upload = inner
            .dev
            .begin_upload(&parent_info.id, &name, size_hint)
            .map_err(map_err)?;
        Ok(Box::new(WpdWriter {
            upload: Some(upload),
            path: path.clone(),
            inner: Arc::clone(&self.inner),
        }))
    }

    fn open_read(&self, path: &DevicePath) -> Result<Box<dyn Read + Send>, TransportError> {
        let mut inner = self.lock()?;
        let info = inner.require(path)?;
        let download = inner.dev.download(&info.id).map_err(map_err)?;
        Ok(Box::new(ComThread(download)))
    }

    fn rename(&self, from: &DevicePath, to: &DevicePath) -> Result<(), TransportError> {
        if from.parent() != to.parent() {
            return Err(TransportError::Unsupported("moving between folders"));
        }
        let mut inner = self.lock()?;
        let info = inner.require(from)?;
        if let Some(existing) = inner.find(to)? {
            inner.dev.delete(&existing.id).map_err(map_err)?;
            inner.forget(to);
        }
        let name = to.file_name().unwrap_or_default();
        inner.dev.rename(&info.id, name).map_err(map_err)?;
        inner.forget(from);
        inner.ids.insert(to.as_str().to_string(), info.id);
        Ok(())
    }

    fn delete(&self, path: &DevicePath) -> Result<(), TransportError> {
        let mut inner = self.lock()?;
        if path.parent().is_none() {
            return Err(TransportError::PermissionDenied("the storage root".into()));
        }
        let info = inner.require(path)?;
        // WPD deletes folders recursively; a filesystem rmdir refuses a
        // non-empty one, and prune relies on that refusal.
        if info.is_folder && !inner.dev.children(&info.id).map_err(map_err)?.is_empty() {
            return Err(TransportError::Other(anyhow::anyhow!(
                "{} is not empty",
                path.as_str()
            )));
        }
        inner.dev.delete(&info.id).map_err(map_err)?;
        inner.forget(path);
        Ok(())
    }

    fn free_space(&self) -> Result<StorageInfo, TransportError> {
        let inner = self.lock()?;
        let info = inner.dev.storage_info(&inner.storage).map_err(map_err)?;
        Ok(StorageInfo {
            total_bytes: info.capacity,
            free_bytes: info.free,
        })
    }

    fn create_playlist_object(
        &self,
        _path: &DevicePath,
        _entries: &[ObjectId],
    ) -> Result<Option<ObjectId>, TransportError> {
        Ok(None)
    }
}

/// An upload in progress. `flush` commits it — the engine flushes once,
/// after the last byte — and only then does the object exist. Dropped
/// unflushed (a cancel, a failed read), the upload is abandoned and
/// nothing is left on the device.
struct WpdWriter {
    upload: Option<wpd::Upload>,
    path: DevicePath,
    inner: Arc<Mutex<Inner>>,
}

fn to_io(e: TransportError) -> std::io::Error {
    let kind = match e {
        TransportError::NoSpace => std::io::ErrorKind::StorageFull,
        TransportError::NotFound(_) => std::io::ErrorKind::NotFound,
        TransportError::PermissionDenied(_) => std::io::ErrorKind::PermissionDenied,
        TransportError::Disconnected => std::io::ErrorKind::NotConnected,
        _ => std::io::ErrorKind::Other,
    };
    std::io::Error::new(kind, e.to_string())
}

impl Write for WpdWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        ensure_com().map_err(to_io)?;
        let upload = self.upload.as_mut().ok_or_else(|| {
            std::io::Error::other(format!("{} was already committed", self.path.as_str()))
        })?;
        upload.write(buf).map_err(|e| to_io(map_io(e)))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let Some(upload) = self.upload.take() else {
            return Ok(());
        };
        ensure_com().map_err(to_io)?;
        let id = upload.commit().map_err(|e| to_io(map_err(e)))?;
        if let Ok(mut inner) = self.inner.lock() {
            inner.ids.insert(self.path.as_str().to_string(), id);
        }
        Ok(())
    }
}

/// A download whose reads first make sure the calling thread is in the
/// COM apartment, like every other entry point here.
struct ComThread<T>(T);

impl<T: Read> Read for ComThread<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        ensure_com().map_err(to_io)?;
        self.0.read(buf).map_err(|e| to_io(map_io(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locator_round_trips_through_the_device_key() {
        let l = Locator {
            device: "SN123:ABC".into(),
            storage: "{0000-1111}".into(),
        };
        assert_eq!(Locator::parse(&l.key()), Some(l));
    }

    #[test]
    fn foreign_and_malformed_keys_are_not_locators() {
        for key in [
            "fs:/mnt/dap",
            "wpd:",
            "wpd:serial",
            "wpd:|storage",
            "wpd:serial|",
        ] {
            assert_eq!(Locator::parse(key), None, "{key}");
        }
    }

    #[test]
    fn reported_file_systems_map_to_kinds() {
        assert_eq!(filesystem_kind(Some("FAT32")), FilesystemKind::Fat32);
        assert_eq!(filesystem_kind(Some("exFAT")), FilesystemKind::ExFat);
        assert_eq!(filesystem_kind(Some("ext4")), FilesystemKind::Ext);
        assert_eq!(filesystem_kind(Some("NTFS")), FilesystemKind::Unknown);
        assert_eq!(filesystem_kind(None), FilesystemKind::Unknown);
    }

    #[test]
    fn hresults_map_to_engine_categories() {
        assert_eq!(categorise(0x8007_048F), Category::Gone);
        assert_eq!(categorise(0x8007_001F), Category::Gone);
        assert_eq!(categorise(0x8007_0070), Category::NoSpace);
        assert_eq!(categorise(0x8003_0070), Category::NoSpace);
        assert_eq!(categorise(0x8007_0005), Category::Denied);
        assert_eq!(categorise(0x8007_0002), Category::NotFound);
        assert_eq!(categorise(0x8000_4005), Category::Other);
    }

    #[test]
    fn errors_without_an_hresult_stay_other() {
        assert!(matches!(
            map_err(anyhow::anyhow!("plain failure")),
            TransportError::Other(_)
        ));
    }

    /// The device answering at the far end of a USB cable is the only
    /// real test of this transport. With one attached, unlocked and in
    /// File transfer mode, `cargo test -- --ignored wpd` runs the shared
    /// conformance suite against its first storage, under a scratch
    /// folder it removes afterwards.
    #[test]
    #[ignore = "needs an MTP device attached"]
    fn wpd_transport_passes_conformance_on_hardware() {
        let first = discover()
            .expect("discover")
            .into_iter()
            .next()
            .expect("no MTP device found: attach one, unlock it and choose File transfer");
        let key = first.locator.key();
        let scratch = DevicePath::new("/TuxTunes-conformance");
        let counter = std::sync::atomic::AtomicUsize::new(0);
        crate::device::transport::conformance::run_suite(&|| {
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root = scratch.join(&format!("case{n}"));
            Box::new(Rooted {
                inner: WpdTransport::open(&key).expect("open"),
                root,
            })
        });
        let t = WpdTransport::open(&key).unwrap();
        let mut inner = t.lock().unwrap();
        if let Some(info) = inner.find(&scratch).unwrap() {
            inner.dev.delete(&info.id).unwrap();
        }
    }

    /// Runs the suite under a scratch folder instead of the storage root,
    /// so a hardware run never touches the user's own files.
    struct Rooted {
        inner: WpdTransport,
        root: DevicePath,
    }

    impl Rooted {
        fn map(&self, p: &DevicePath) -> DevicePath {
            p.as_str()
                .split('/')
                .filter(|s| !s.is_empty())
                .fold(self.root.clone(), |acc, s| acc.join(s))
        }

        fn unmap(&self, mut s: ObjectStat) -> ObjectStat {
            let rel = s
                .path
                .as_str()
                .strip_prefix(self.root.as_str())
                .unwrap_or("/")
                .to_string();
            s.path = DevicePath::new(&rel);
            s
        }
    }

    impl DeviceTransport for Rooted {
        fn capabilities(&self) -> Capabilities {
            self.inner.capabilities()
        }
        fn list(&self, dir: &DevicePath) -> Result<Vec<ObjectStat>, TransportError> {
            Ok(self
                .inner
                .list(&self.map(dir))?
                .into_iter()
                .map(|s| self.unmap(s))
                .collect())
        }
        fn stat(&self, path: &DevicePath) -> Result<Option<ObjectStat>, TransportError> {
            Ok(self.inner.stat(&self.map(path))?.map(|s| self.unmap(s)))
        }
        fn mkdir_all(&self, dir: &DevicePath) -> Result<ObjectId, TransportError> {
            self.inner.mkdir_all(&self.map(dir))
        }
        fn open_write(
            &self,
            path: &DevicePath,
            size_hint: u64,
        ) -> Result<Box<dyn Write + Send>, TransportError> {
            self.inner.mkdir_all(&self.root)?;
            self.inner.open_write(&self.map(path), size_hint)
        }
        fn open_read(&self, path: &DevicePath) -> Result<Box<dyn Read + Send>, TransportError> {
            self.inner.open_read(&self.map(path))
        }
        fn rename(&self, from: &DevicePath, to: &DevicePath) -> Result<(), TransportError> {
            self.inner.rename(&self.map(from), &self.map(to))
        }
        fn delete(&self, path: &DevicePath) -> Result<(), TransportError> {
            self.inner.delete(&self.map(path))
        }
        fn free_space(&self) -> Result<StorageInfo, TransportError> {
            self.inner.free_space()
        }
        fn create_playlist_object(
            &self,
            path: &DevicePath,
            entries: &[ObjectId],
        ) -> Result<Option<ObjectId>, TransportError> {
            self.inner.create_playlist_object(&self.map(path), entries)
        }
    }
}

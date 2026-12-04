/** How TuxTunes reaches a device. */
export type DeviceKind = 'mtp' | 'wpd' | 'filesystem';

/**
 * One thing selected for a device. Albums carry their
 * `(albumArtist, album)` pair rather than an id, because the library
 * has no albums table — only a grouping over tracks.
 */
export type SelectionEntry =
  | { kind: 'playlist'; id: number }
  | { kind: 'smart'; id: number }
  | { kind: 'album'; album_artist: string; album: string }
  | { kind: 'all' };

export interface Device {
  id: number;
  name: string;
  kind: DeviceKind;
  deviceKey: string;
  /** Pruning is suppressed: the key could match the wrong hardware. */
  keyIsWeak: boolean;
  rootPath: string;
  mountPath: string | null;
  lastSeenAt: string | null;
  lastSyncAt: string | null;
  selection: SelectionEntry[];
  layoutTemplate: string;
  autoSync: boolean;
  mirrorDeletes: boolean;
  writePlaylistObjects: boolean;
}

export interface DeviceRaw {
  id: number;
  name: string;
  kind: DeviceKind;
  device_key: string;
  key_is_weak: boolean;
  root_path: string;
  mount_path: string | null;
  last_seen_at: string | null;
  last_sync_at: string | null;
  selection: SelectionEntry[];
  layout_template: string;
  auto_sync: boolean;
  mirror_deletes: boolean;
  write_playlist_objects: boolean;
}

export function mapDevice(r: DeviceRaw): Device {
  return {
    id: r.id,
    name: r.name,
    kind: r.kind,
    deviceKey: r.device_key,
    keyIsWeak: r.key_is_weak,
    rootPath: r.root_path,
    mountPath: r.mount_path,
    lastSeenAt: r.last_seen_at,
    lastSyncAt: r.last_sync_at,
    selection: r.selection,
    layoutTemplate: r.layout_template,
    autoSync: r.auto_sync,
    mirrorDeletes: r.mirror_deletes,
    writePlaylistObjects: r.write_playlist_objects,
  };
}

/**
 * Where a device is reached, for display: its mount for a filesystem
 * device, the transport's name otherwise. A WPD/MTP key is an internal
 * serial-and-storage id, not something to show a person.
 */
export function deviceLocation(d: Pick<Device, 'kind' | 'mountPath' | 'deviceKey'>): string {
  if (d.kind === 'wpd') return 'MTP (Windows)';
  if (d.kind === 'mtp') return 'MTP';
  return d.mountPath ?? d.deviceKey;
}

/** Settings the device panel can change. */
export interface DeviceSettings {
  name: string;
  root_path: string;
  layout_template: string;
  auto_sync: boolean;
  mirror_deletes: boolean;
  write_playlist_objects: boolean;
}

export type DevicePhase =
  | 'enumerating'
  | 'planning'
  | 'transcoding'
  | 'uploading'
  | 'playlists'
  | 'pulling_stats'
  | 'pruning'
  | 'finalizing';

export interface DeviceProgress {
  deviceId: number;
  phase: DevicePhase;
  current: number;
  total: number;
  message: string;
}

export type DeviceWarningKind =
  | 'unsupported_codec'
  | 'missing_source_file'
  | 'path_truncated'
  | 'name_collision'
  | 'playlist_object_failed'
  | 'upload_failed'
  | 'delete_failed'
  | 'out_of_space';

export interface DeviceWarning {
  deviceId: number;
  kind: DeviceWarningKind;
  detail: string;
}

export interface DeviceComplete {
  deviceId: number;
  added: number;
  replaced: number;
  unchanged: number;
  deleted: number;
  playlistsWritten: number;
  skipped: number;
  bytesWritten: number;
  /** The user stopped the run; the counts describe what did land. */
  cancelled: boolean;
}

export interface DeviceFailed {
  deviceId: number;
  error: string;
}

/** What a sync would do, from `preview_device_sync`. */
export interface SyncPlanSummary {
  adds: number;
  replaces: number;
  unchanged: number;
  deletes: number;
  skips: number;
  bytesOut: number;
  freeBytes: number | null;
  totalBytes: number | null;
}

export interface SyncPlanSummaryRaw {
  adds: number;
  replaces: number;
  unchanged: number;
  deletes: number;
  skips: number;
  bytes_out: number;
  free_bytes: number | null;
  total_bytes: number | null;
}

export function mapPlanSummary(r: SyncPlanSummaryRaw): SyncPlanSummary {
  return {
    adds: r.adds,
    replaces: r.replaces,
    unchanged: r.unchanged,
    deletes: r.deletes,
    skips: r.skips,
    bytesOut: r.bytes_out,
    freeBytes: r.free_bytes,
    totalBytes: r.total_bytes,
  };
}

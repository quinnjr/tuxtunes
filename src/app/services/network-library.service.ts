import { Injectable, inject, signal } from '@angular/core';
import { AddFolderSummary, LibraryService } from './library.service';
import { TauriService } from './tauri.service';

/** Whether a network library's share can be reached right now. */
export type NetworkAvailability = 'online' | 'offline' | 'not_responding';

/** A folder on a mounted NAS share whose tracks play in place. */
export interface NetworkLibrary {
  name: string;
  root: string;
  availability: NetworkAvailability;
  trackCount: number;
}

/**
 * Network libraries: folders on a mounted NAS share (SMB, NFS, a drive
 * letter or UNC path) that TuxTunes scans and plays without copying.
 */
@Injectable({ providedIn: 'root' })
export class NetworkLibraryService {
  private readonly tauri = inject(TauriService);
  private readonly library = inject(LibraryService);

  readonly libraries = signal<NetworkLibrary[]>([]);
  /** Root of the library being added or rescanned, while it runs. */
  readonly scanning = signal<string | null>(null);

  /** Re-read the list and re-probe every share. */
  async refresh(): Promise<void> {
    this.libraries.set(await this.tauri.invoke<NetworkLibrary[]>('list_network_libraries'));
  }

  /** Register `root` and scan it in place. */
  async add(root: string, name: string | null): Promise<AddFolderSummary> {
    return this.scan(root, () =>
      this.tauri.invoke<AddFolderSummary>('add_network_library', { root, name }),
    );
  }

  /** Pick up files added on the share since the last scan. */
  async rescan(root: string): Promise<AddFolderSummary> {
    return this.scan(root, () =>
      this.tauri.invoke<AddFolderSummary>('rescan_network_library', { root }),
    );
  }

  /** Unregister a library; its tracks stay in the library. */
  async remove(root: string): Promise<void> {
    await this.tauri.invoke<void>('remove_network_library', { root });
    await this.refresh();
  }

  private async scan(
    root: string,
    run: () => Promise<AddFolderSummary>,
  ): Promise<AddFolderSummary> {
    this.scanning.set(root);
    try {
      const summary = await run();
      // The files are in the library whether or not the views manage
      // to re-read them, so a refresh failure must not turn a
      // successful scan into an error.
      await Promise.all([this.library.refreshTracks(), this.library.refreshStats()]).catch(
        (error: unknown) => console.error('failed to refresh the library after a scan', error),
      );
      return summary;
    } finally {
      this.scanning.set(null);
      // Registered even when the scan failed (an unmounted share), so
      // the list changes either way.
      await this.refresh().catch((error: unknown) =>
        console.error('failed to refresh network libraries', error),
      );
    }
  }
}

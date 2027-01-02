import { Injectable, OnDestroy, inject, signal } from '@angular/core';
import { type UnlistenFn } from '@tauri-apps/api/event';
import { AddFolderSummary, LibraryService } from './library.service';
import { TauriService } from './tauri.service';

/**
Whether a network library's share can be reached right now.
*/
export type NetworkAvailability = 'online' | 'offline' | 'not_responding';

/**
A folder on a mounted NAS share whose tracks play in place.
*/
export interface NetworkLibrary {
  name: string;
  root: string;
  availability: NetworkAvailability;
  trackCount: number;
}

/**
Outcome line of the last add, rescan or remove. `root` is the library
it belongs to, or null for the add form (whose library may not exist).
*/
export interface NetworkOutcome {
  root: string | null;
  text: string;
  error: boolean;
}

/**
How far an add or rescan has got (`network:scan-progress`).
*/
export interface ScanProgress {
  root: string;
  current: number;
  total: number;
}

/**
Network libraries: folders on a mounted NAS share (SMB, NFS, a drive
letter or UNC path) that TuxTunes scans and plays without copying.
*/
@Injectable({ providedIn: 'root' })
export class NetworkLibraryService implements OnDestroy {
  private readonly tauri = inject(TauriService);
  private readonly library = inject(LibraryService);
  private readonly unlisteners: UnlistenFn[] = [];
  private destroyed = false;

  readonly libraries = signal<NetworkLibrary[]>([]);
  /**
  Root of the library being added or rescanned, while it runs.
  */
  readonly scanning = signal<string | null>(null);
  /**
  Progress of the running scan, once the share has been walked.
  */
  readonly scanProgress = signal<ScanProgress | null>(null);
  /**
  Result of the last action, shown by the settings tab.
  */
  readonly outcome = signal<NetworkOutcome | null>(null);

  constructor() {
    void this.subscribe().catch((error: unknown) =>
      console.error('failed to subscribe to network:scan-progress', error),
    );
  }

  private async subscribe(): Promise<void> {
    const off = await this.tauri.listen<ScanProgress>('network:scan-progress', (p) => {
      if (p.root === this.scanning()) this.scanProgress.set(p);
    });
    if (this.destroyed) {
      off();
      return;
    }
    this.unlisteners.push(off);
  }

  private async scan(
    root: string,
    run: () => Promise<AddFolderSummary>,
  ): Promise<AddFolderSummary> {
    this.scanning.set(root);
    this.scanProgress.set(null);
    try {
      return await run();
    } finally {
      this.scanning.set(null);
      this.scanProgress.set(null);
      // Even a failed scan may have added tracks before the share
      // stopped answering, and a failed add still registers the
      // library, so the views and the list are re-read either way. A
      // refresh failure must not turn a successful scan into an error.
      try {
        await Promise.all([
          this.library.refreshTracks(),
          this.library.refreshStats(),
          this.refresh(),
        ]);
      } catch (error) {
        console.error('failed to refresh after a scan', error);
      }
    }
  }

  ngOnDestroy(): void {
    this.destroyed = true;
    for (const off of this.unlisteners) off();
    this.unlisteners.length = 0;
  }

  /**
  Re-read the list and re-probe every share.
  */
  async refresh(): Promise<void> {
    this.libraries.set(await this.tauri.invoke<NetworkLibrary[]>('list_network_libraries'));
  }

  /**
  Register `root` and scan it in place.
  */
  async add(root: string, name: string | null): Promise<AddFolderSummary> {
    return this.scan(root, () =>
      this.tauri.invoke<AddFolderSummary>('add_network_library', { root, name }),
    );
  }

  /**
  Pick up files added on the share since the last scan.
  */
  async rescan(root: string): Promise<AddFolderSummary> {
    return this.scan(root, () =>
      this.tauri.invoke<AddFolderSummary>('rescan_network_library', { root }),
    );
  }

  /**
  Unregister a library; its tracks stay in the library.
  */
  async remove(root: string): Promise<void> {
    await this.tauri.invoke<void>('remove_network_library', { root });
    await this.refresh();
  }
}

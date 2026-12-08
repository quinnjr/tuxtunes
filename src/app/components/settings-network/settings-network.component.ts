import { Component, OnInit, inject, signal, ChangeDetectionStrategy } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { AddFolderSummary } from '../../services/library.service';
import {
  NetworkAvailability,
  NetworkLibrary,
  NetworkLibraryService,
} from '../../services/network-library.service';
import { UiService } from '../../services/ui.service';

@Component({
  selector: 'app-settings-network',
  imports: [FormsModule],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './settings-network.component.html',
})
export class SettingsNetworkComponent implements OnInit {
  protected readonly network = inject(NetworkLibraryService);
  private readonly ui = inject(UiService);

  /** Folder picked for a new library, before it is added. */
  protected readonly draftRoot = signal<string | null>(null);
  protected readonly draftName = signal('');
  /** Result line of the last add or rescan, keyed by library root. */
  protected readonly lastScan = signal<{ root: string; text: string } | null>(null);
  protected readonly loaded = signal(false);

  ngOnInit(): void {
    void this.reload();
  }

  protected async reload(): Promise<void> {
    const ok = await this.ui.guard(this.network.refresh());
    this.loaded.set(ok !== null || this.loaded());
  }

  protected async pickFolder(): Promise<void> {
    const picked = await this.ui.pickDirectory();
    if (picked === null) return;
    this.draftRoot.set(picked);
    if (this.draftName().trim() === '') {
      this.draftName.set(/[^\\/]+(?=[\\/]*$)/.exec(picked)?.[0] ?? '');
    }
  }

  protected async add(): Promise<void> {
    const root = this.draftRoot();
    if (root === null) return;
    const name = this.draftName().trim() || null;
    const summary = await this.ui.guard(this.network.add(root, name));
    // A failed scan (an unmounted share) still registers the library,
    // so the draft is cleared either way unless registering itself was
    // refused, in which case the list does not contain it.
    if (summary !== null || this.network.libraries().some((l) => l.root === root)) {
      this.draftRoot.set(null);
      this.draftName.set('');
    }
    if (summary !== null) this.lastScan.set({ root, text: describeScan(summary) });
  }

  protected async rescan(lib: NetworkLibrary): Promise<void> {
    const summary = await this.ui.guard(this.network.rescan(lib.root));
    if (summary !== null) this.lastScan.set({ root: lib.root, text: describeScan(summary) });
  }

  protected remove(lib: NetworkLibrary): void {
    this.ui.confirm.set({
      title: 'Remove Network Library',
      message:
        `Stop treating “${lib.name}” as a network library? Its ` +
        `${lib.trackCount.toLocaleString()} track${lib.trackCount === 1 ? '' : 's'} stay in ` +
        `your library and nothing on the share is touched, but they will be handled like ` +
        `local files: Reorganize will copy them into the library folder, and they show as ` +
        `missing while the share is offline.`,
      confirmLabel: 'Remove',
      destructive: true,
      onConfirm: async () => {
        await this.ui.guard(this.network.remove(lib.root));
      },
    });
  }

  protected statusLabel(a: NetworkAvailability): string {
    switch (a) {
      case 'online': {
        return 'Online';
      }
      case 'offline': {
        return 'Offline';
      }
      case 'not_responding': {
        return 'Not responding';
      }
    }
  }
}

/** One line for a finished scan. */
export function describeScan(s: AddFolderSummary): string {
  const parts = [`${s.added.toLocaleString()} added`];
  if (s.skipped > 0) parts.push(`${s.skipped.toLocaleString()} already in the library`);
  if (s.failed.length > 0) {
    parts.push(`${s.failed.length.toLocaleString()} could not be read`);
  }
  return parts.join(', ');
}

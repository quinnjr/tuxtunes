import { Component, OnInit, inject, signal, ChangeDetectionStrategy } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { AddFolderSummary } from '../../services/library.service';
import {
  NetworkAvailability,
  NetworkLibrary,
  NetworkLibraryService,
  NetworkOutcome,
} from '../../services/network-library.service';
import { isPathUnder } from '../../services/playback.service';
import { UiService } from '../../services/ui.service';
import { toErrorMessage } from '../../utils/errors';

@Component({
  selector: 'app-settings-network',
  imports: [FormsModule],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './settings-network.component.html',
})
export class SettingsNetworkComponent implements OnInit {
  private readonly ui = inject(UiService);

  /**
  Whether `draftName` still holds the name filled in from the folder.
  */
  private nameIsAutomatic = true;

  protected readonly network = inject(NetworkLibraryService);

  /**
  Folder picked for a new library, before it is added.
  */
  protected readonly draftRoot = signal<string | null>(null);
  protected readonly draftName = signal('');

  /**
  Result of the last action, shown inline: the settings sheet covers
  the status bar, so errors reported there would go unseen. Kept in
  the service so a scan that finishes after the user left the tab
  still reports when they come back.
  */
  protected readonly outcome = this.network.outcome;
  /**
  False until the first list attempt has finished, either way.
  */
  protected readonly loaded = signal(false);
  protected readonly checking = signal(false);
  protected readonly removing = signal<string | null>(null);

  private clearDraft(): void {
    this.draftRoot.set(null);
    this.draftName.set('');
    this.nameIsAutomatic = true;
  }

  ngOnInit(): void {
    void this.reload();
  }

  protected async reload(): Promise<void> {
    this.checking.set(true);
    try {
      await this.network.refresh();
      if (this.outcome()?.error && this.outcome()?.root === null) this.outcome.set(null);
    } catch (error) {
      this.outcome.set({ root: null, text: toErrorMessage(error), error: true });
    } finally {
      this.checking.set(false);
      this.loaded.set(true);
    }
  }

  protected async pickFolder(): Promise<void> {
    const picked = await this.ui.pickDirectory();
    if (picked === null) return;
    this.draftRoot.set(picked);
    if (!(this.nameIsAutomatic || this.draftName().trim() === '')) {
      return;
    }

    this.draftName.set(/[^\\/]+(?=[\\/]*$)/.exec(picked)?.[0] ?? '');
    this.nameIsAutomatic = true;
  }

  protected editName(name: string): void {
    this.draftName.set(name);
    this.nameIsAutomatic = name.trim() === '';
  }

  protected async add(): Promise<void> {
    const root = this.draftRoot();
    if (root === null) return;
    const name = this.draftName().trim() || null;
    this.outcome.set(null);
    try {
      const summary = await this.network.add(root, name);
      this.clearDraft();
      this.outcome.set({ root, text: describeScan(summary), error: false });
    } catch (error) {
      const text = toErrorMessage(error);
      // A failed scan (an unmounted share) still registers the library:
      // report it on its row and clear the form. A refused registration
      // (an overlapping folder) stays in the form to be corrected.
      const isRegistered = this.network
        .libraries()
        .some((l) => isPathUnder(l.root, root) && isPathUnder(root, l.root));
      if (isRegistered) this.clearDraft();
      this.outcome.set({ root: isRegistered ? root : null, text, error: true });
    }
  }

  protected async rescan(lib: NetworkLibrary): Promise<void> {
    this.outcome.set(null);
    try {
      const summary = await this.network.rescan(lib.root);
      this.outcome.set({ root: lib.root, text: describeScan(summary), error: false });
    } catch (error) {
      this.outcome.set({ root: lib.root, text: toErrorMessage(error), error: true });
    }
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
        this.removing.set(lib.root);
        try {
          await this.network.remove(lib.root);
          if (this.outcome()?.root === lib.root) this.outcome.set(null);
        } catch (error) {
          this.outcome.set({ root: lib.root, text: toErrorMessage(error), error: true });
        } finally {
          this.removing.set(null);
        }
      },
    });
  }

  /**
  Whether any action is in flight, which locks the others.
  */
  protected busy(): boolean {
    return this.network.scanning() !== null || this.removing() !== null;
  }

  /**
  "Scanning 120 of 4,000…" for the library at `root`, else null.
  */
  protected scanStatus(root: string | null): string | null {
    if (this.network.scanning() === null || this.network.scanning() !== root) return null;
    const p = this.network.scanProgress();
    return p === null
      ? 'Looking for music… large shares take a while.'
      : `Scanning ${p.current.toLocaleString()} of ${p.total.toLocaleString()} files…`;
  }

  /**
  The outcome line for `root` (null: the add form), if any.
  */
  protected outcomeFor(root: string | null): NetworkOutcome | null {
    const o = this.outcome();
    return o?.root === root ? o : null;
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

/**
One line for a finished scan.
*/
export function describeScan(s: AddFolderSummary): string {
  const parts = [`${s.added.toLocaleString()} added`];
  if (s.skipped > 0) parts.push(`${s.skipped.toLocaleString()} already in the library`);
  if (s.failed.length > 0) {
    parts.push(`${s.failed.length.toLocaleString()} could not be read`);
  }
  return parts.join(', ');
}

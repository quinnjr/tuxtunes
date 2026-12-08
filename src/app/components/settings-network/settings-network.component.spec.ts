import { TestBed } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import { NetworkLibrary, NetworkLibraryService } from '../../services/network-library.service';
import { UiService } from '../../services/ui.service';
import { appProviders, defaultInvoke, tauriStub } from '../../test-helpers';
import { SettingsNetworkComponent, describeScan } from './settings-network.component';

interface Internals {
  draftRoot: { set(v: string | null): void; (): string | null };
  draftName: { set(v: string): void; (): string };
  outcome(): { root: string | null; text: string; error: boolean } | null;
  pickFolder(): Promise<void>;
  editName(name: string): void;
  scanStatus(root: string | null): string | null;
  add(): Promise<void>;
  rescan(lib: NetworkLibrary): Promise<void>;
  remove(lib: NetworkLibrary): void;
}

const NAS: NetworkLibrary = {
  name: 'NAS',
  root: '/mnt/nas/music',
  availability: 'online',
  trackCount: 1200,
};

async function setup(
  opts: { libs?: NetworkLibrary[]; addFails?: string; refuse?: string; picks?: string[] } = {},
) {
  const picks = [...(opts.picks ?? [])];
  let libs = [...(opts.libs ?? [])];
  const stub = tauriStub(async (cmd, args) => {
    switch (cmd) {
      case 'list_network_libraries': {
        return libs;
      }
      case 'add_network_library': {
        if (opts.refuse) throw new Error(opts.refuse);
        const root = args?.['root'] as string;
        libs = [
          ...libs,
          {
            name: (args?.['name'] as string | null) ?? 'x',
            root,
            availability: 'online',
            trackCount: 3,
          },
        ];
        if (opts.addFails) throw new Error(opts.addFails);
        return { added: 3, skipped: 0, failed: [] };
      }
      case 'rescan_network_library': {
        return { added: 2, skipped: 1200, failed: ['bad.flac'] };
      }
      case 'remove_network_library': {
        libs = libs.filter((l) => l.root !== args?.['root']);
        return null;
      }
      default: {
        return defaultInvoke(cmd);
      }
    }
  });
  TestBed.configureTestingModule({
    imports: [SettingsNetworkComponent],
    providers: [...appProviders(stub), NetworkLibraryService],
  });
  const fixture = TestBed.createComponent(SettingsNetworkComponent);
  fixture.detectChanges();
  await fixture.whenStable();
  fixture.detectChanges();
  const cmp = fixture.componentInstance as unknown as Internals;
  const ui = TestBed.inject(UiService);
  ui.pickDirectory = async () => picks.shift() ?? null;
  return { stub, fixture, cmp, ui };
}

describe('SettingsNetworkComponent', () => {
  it('lists libraries with their status and track count', async () => {
    const { fixture } = await setup({
      libs: [
        NAS,
        { ...NAS, name: 'Old', root: '/mnt/old', availability: 'offline', trackCount: 1 },
      ],
    });
    const rows = (fixture.nativeElement as HTMLElement).querySelectorAll(
      '[data-testid="network-library"]',
    );
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain('Online');
    expect(rows[0].textContent).toContain('1,200 tracks');
    expect(rows[1].textContent).toContain('Offline');
    expect(rows[1].textContent).toContain('1 track');
  });

  it('adds the picked folder with its name and reports the scan', async () => {
    const { stub, cmp, fixture } = await setup();
    cmp.draftRoot.set('/mnt/nas/music');
    cmp.draftName.set('  Living Room  ');
    await cmp.add();
    fixture.detectChanges();

    expect(stub.invoke).toHaveBeenCalledWith('add_network_library', {
      root: '/mnt/nas/music',
      name: 'Living Room',
    });
    expect(cmp.draftRoot()).toBeNull();
    expect(cmp.outcome()).toEqual({ root: '/mnt/nas/music', text: '3 added', error: false });
    expect(
      (fixture.nativeElement as HTMLElement).querySelectorAll('[data-testid="network-library"]'),
    ).toHaveLength(1);
  });

  it('keeps a library that registered but could not be scanned, and shows the error on it', async () => {
    const { cmp, fixture } = await setup({ addFails: '“music” is offline or empty.' });
    cmp.draftRoot.set('/mnt/nas/music');
    await cmp.add();
    fixture.detectChanges();

    expect(cmp.draftRoot()).toBeNull();
    expect(TestBed.inject(NetworkLibraryService).libraries()).toHaveLength(1);
    const row = (fixture.nativeElement as HTMLElement).querySelector(
      '[data-testid="network-library"]',
    );
    expect(row?.textContent).toContain('offline or empty');
  });

  it('shows a refused registration inline and keeps the form filled in', async () => {
    const { cmp, fixture } = await setup({ refuse: 'overlaps the managed library folder' });
    cmp.draftRoot.set('/home/me/Music/TuxTunes/nas');
    await cmp.add();
    fixture.detectChanges();

    expect(cmp.draftRoot()).toBe('/home/me/Music/TuxTunes/nas');
    const status = (fixture.nativeElement as HTMLElement).querySelector(
      '[data-testid="network-add-status"]',
    );
    expect(status?.textContent).toContain('overlaps the managed library folder');
  });

  it('names the library after the folder until the user types a name', async () => {
    const { cmp } = await setup({ picks: ['/mnt/a/Music/', String.raw`Z:\Other`, '/mnt/c'] });
    await cmp.pickFolder();
    expect(cmp.draftName()).toBe('Music');
    await cmp.pickFolder();
    expect(cmp.draftName()).toBe('Other');
    cmp.editName('Living Room');
    await cmp.pickFolder();
    expect(cmp.draftName()).toBe('Living Room');
  });

  it('shows scan progress for the library being scanned', async () => {
    const { stub, cmp } = await setup({ libs: [NAS] });
    const network = TestBed.inject(NetworkLibraryService);
    network.scanning.set(NAS.root);
    expect(cmp.scanStatus(NAS.root)).toContain('Looking for music');
    stub.emit('network:scan-progress', { root: NAS.root, current: 1200, total: 4000 });
    expect(cmp.scanStatus(NAS.root)).toBe('Scanning 1,200 of 4,000 files…');
    expect(cmp.scanStatus(null)).toBeNull();
  });

  it('rescans and summarizes what changed', async () => {
    const { cmp } = await setup({ libs: [NAS] });
    await cmp.rescan(NAS);
    expect(cmp.outcome()?.text).toBe('2 added, 1,200 already in the library, 1 could not be read');
  });

  it('asks before removing and keeps the tracks', async () => {
    const { stub, cmp, ui } = await setup({ libs: [NAS] });
    cmp.remove(NAS);
    const req = ui.confirm();
    expect(req?.message).toContain('stay in your library');
    expect(stub.invoke).not.toHaveBeenCalledWith('remove_network_library', expect.anything());
    await req?.onConfirm();
    expect(stub.invoke).toHaveBeenCalledWith('remove_network_library', { root: NAS.root });
    expect(TestBed.inject(NetworkLibraryService).libraries()).toHaveLength(0);
  });
});

describe('describeScan', () => {
  it('only mentions non-zero extras', () => {
    expect(describeScan({ added: 0, skipped: 0, failed: [] })).toBe('0 added');
  });
});

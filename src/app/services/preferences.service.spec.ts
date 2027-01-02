import { Injector, runInInjectionContext } from '@angular/core';
import { describe, expect, it, vi } from 'vitest';
import { PreferencesService } from './preferences.service';
import { TauriService } from './tauri.service';

type InvokeMock = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

/**
Build the PreferencesService against a stub TauriService. Using
`runInInjectionContext` avoids the full TestBed bootstrap while still
letting Angular's `inject()` resolve the dep.
*/
function build(invoke: InvokeMock): {
  svc: PreferencesService;
  invoke: ReturnType<typeof vi.fn>;
  emit: (event: string, payload?: unknown) => void;
} {
  const invokeSpy = vi.fn(invoke as never);
  const listeners = new Map<string, ((p: unknown) => void)[]>();
  const listen = vi.fn(async (event: string, h: (p: unknown) => void) => {
    listeners.set(event, [...(listeners.get(event) ?? []), h]);
    return () => undefined;
  });
  const emit = (event: string, payload: unknown = undefined) => {
    const handlers = listeners.get(event) ?? [];
    for (const h of handlers) h(payload);
  };
  const stubTauri = { invoke: invokeSpy, listen } as unknown as TauriService;
  const injector = Injector.create({
    providers: [
      { provide: TauriService, useValue: stubTauri },
      { provide: PreferencesService, useClass: PreferencesService },
    ],
  });
  const svc = runInInjectionContext(injector, () => injector.get(PreferencesService));
  return { svc, invoke: invokeSpy, emit };
}

describe('PreferencesService', () => {
  it('initializes signals to their defaults', () => {
    const { svc } = build(async () => {});
    expect(svc.libraryRoot()).toBe('');
    expect(svc.organizeScheme()).toBe('');
    expect(svc.keepOrganized()).toBe(true);
  });

  it('refresh() pulls all three keys in parallel and writes them to signals', async () => {
    const responses: Record<string, unknown> = {
      get_library_root: '/music',
      get_organize_scheme: '{title}.{ext}',
      get_keep_organized: false,
    };
    const { svc, invoke } = build(async (cmd) => responses[cmd]);
    await svc.refresh();
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(svc.libraryRoot()).toBe('/music');
    expect(svc.organizeScheme()).toBe('{title}.{ext}');
    expect(svc.keepOrganized()).toBe(false);
  });

  it('setLibraryRoot() forwards the path and updates the signal', async () => {
    const { svc, invoke } = build(async () => {});
    await svc.setLibraryRoot('/new/path');
    expect(invoke).toHaveBeenCalledWith('set_library_root', { path: '/new/path' });
    expect(svc.libraryRoot()).toBe('/new/path');
  });

  it('setOrganizeScheme() forwards the scheme and updates the signal', async () => {
    const { svc, invoke } = build(async () => {});
    await svc.setOrganizeScheme('{album}/{title}.{ext}');
    expect(invoke).toHaveBeenCalledWith('set_organize_scheme', {
      scheme: '{album}/{title}.{ext}',
    });
    expect(svc.organizeScheme()).toBe('{album}/{title}.{ext}');
  });

  it('setKeepOrganized() forwards the flag and updates the signal', async () => {
    const { svc, invoke } = build(async () => {});
    await svc.setKeepOrganized(false);
    expect(invoke).toHaveBeenCalledWith('set_keep_organized', { keep: false });
    expect(svc.keepOrganized()).toBe(false);
  });
});

describe('negative cases', () => {
  it('setLibraryRoot() rejects when the backend throws and leaves libraryRoot() unchanged', async () => {
    const { svc } = build(async () => {
      throw new Error('write failed');
    });
    await expect(svc.setLibraryRoot('/bad')).rejects.toThrow('write failed');
    expect(svc.libraryRoot()).toBe('');
  });

  it('setOrganizeScheme() rejects when the backend throws and leaves organizeScheme() unchanged', async () => {
    const { svc } = build(async () => {
      throw new Error('write failed');
    });
    await expect(svc.setOrganizeScheme('{bad}')).rejects.toThrow('write failed');
    expect(svc.organizeScheme()).toBe('');
  });

  it('setKeepOrganized() rejects when the backend throws and leaves keepOrganized() unchanged', async () => {
    const { svc } = build(async () => {
      throw new Error('write failed');
    });
    await expect(svc.setKeepOrganized(false)).rejects.toThrow('write failed');
    expect(svc.keepOrganized()).toBe(true);
  });

  it('consolidateLibrary() queues the pass and tracks it through to the summary', async () => {
    const { svc, invoke, emit } = build(async () => undefined);
    await Promise.resolve(); // listener registration settles

    expect(svc.consolidateProgress()).toBeNull();

    await svc.consolidateLibrary();
    expect(invoke).toHaveBeenCalledWith('consolidate_library');
    // Queued, not finished: the pass reports through events.
    expect(svc.consolidateProgress()).toEqual({ current: 0, total: 0 });

    emit('fs:consolidate-progress', { current: 25, total: 100 });
    expect(svc.consolidateProgress()).toEqual({ current: 25, total: 100 });

    const summary = { total: 100, moved: 40, copied: 10, in_place: 49, failed: 1 };
    emit('fs:consolidate-complete', summary);
    expect(svc.consolidateProgress()).toBeNull();
    expect(svc.consolidateResult()).toEqual(summary);
  });

  it('consolidateLibrary() clears the running state when the command rejects', async () => {
    const { svc } = build(async () => {
      throw new Error('worker has exited');
    });
    await Promise.resolve();

    await expect(svc.consolidateLibrary()).rejects.toThrow('worker has exited');
    expect(svc.consolidateProgress()).toBeNull();
  });

  it('a stale result is cleared when a new pass starts', async () => {
    const { svc, emit } = build(async () => undefined);
    await Promise.resolve();
    emit('fs:consolidate-complete', { total: 1, moved: 1, copied: 0, in_place: 0, failed: 0 });
    expect(svc.consolidateResult()).not.toBeNull();

    await svc.consolidateLibrary();
    expect(svc.consolidateResult()).toBeNull();
  });
});

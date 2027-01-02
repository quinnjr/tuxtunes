import { TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ContextMenuService, type ContextMenuItem } from '../../services/context-menu.service';
import { LibraryService, type Playlist } from '../../services/library.service';
import { PlaybackService, type TrackRow } from '../../services/playback.service';
import { UiService, type PlaylistAlbumSort } from '../../services/ui.service';
import { appProviders, installTauriBridge, removeTauriBridge, tauriStub } from '../../test-helpers';
import {
  PlaylistAlbumPickerComponent,
  UNKNOWN_ALBUM,
  UNKNOWN_ARTIST,
  formatRating,
  groupByAlbum,
  sortAlbums,
  type PlaylistAlbum,
} from './playlist-album-picker.component';

beforeEach(() => installTauriBridge());
afterEach(removeTauriBridge);

const TRACK = (id: number, overrides: Partial<TrackRow> = {}): TrackRow => ({
  id,
  title: `T${id}`,
  artist: 'Artist',
  album: 'Album',
  albumArtist: 'Artist',
  genre: null,
  year: 2001,
  trackNumber: null,
  discNumber: null,
  durationMs: 1000,
  filePath: `/tmp/${id}.flac`,
  sampleRate: null,
  bitDepth: null,
  kind: null,
  playCount: 0,
  skipCount: 0,
  missing: false,
  artworkPath: null,
  rating: 0,
  albumRating: 0,
  dateAdded: null,
  ...overrides,
});

const PLAYLIST = (overrides: Partial<Playlist> = {}): Playlist => ({
  id: 3,
  name: 'Mix',
  kind: 'regular',
  parentId: null,
  sortOrder: 0,
  trackCount: 1,
  synced: false,
  ...overrides,
});

interface Internals {
  albums(): PlaylistAlbum[];
  selectedAlbum(): PlaylistAlbum | null;
  isSelected(a: PlaylistAlbum): boolean;
  select(a: PlaylistAlbum): void;
  onCardVisible(a: PlaylistAlbum): void;
  playFrom(a: PlaylistAlbum, t: TrackRow): Promise<void>;
  playAlbum(a: PlaylistAlbum): Promise<void>;
  queueAlbum(a: PlaylistAlbum): void;
  playNextAlbum(a: PlaylistAlbum): void;
  onAlbumContextMenu(a: PlaylistAlbum, event: MouseEvent): void;
  onTrackContextMenu(a: PlaylistAlbum, t: TrackRow, event: MouseEvent): void;
  coverUrl(p: string | null): string | null;
}

/**
`beforeRender` runs after the services exist but before the first
change detection: the in-view directive fires synchronously without
an IntersectionObserver, so artwork spies must be in place by then.
*/
function setup(rows: TrackRow[], beforeRender: (library: LibraryService) => void = () => {}) {
  const stub = tauriStub();
  TestBed.configureTestingModule({
    imports: [PlaylistAlbumPickerComponent],
    providers: appProviders(stub),
  });
  const library = TestBed.inject(LibraryService);
  library.tracks.set(rows);
  beforeRender(library);
  const fixture = TestBed.createComponent(PlaylistAlbumPickerComponent);
  fixture.detectChanges();
  return {
    fixture,
    stub,
    library,
    cmp: fixture.componentInstance as unknown as Internals,
    el: fixture.nativeElement as HTMLElement,
    playback: TestBed.inject(PlaybackService),
    ctx: TestBed.inject(ContextMenuService),
    ui: TestBed.inject(UiService),
  };
}

function captureMenu(ctx: ContextMenuService): () => ContextMenuItem[] {
  let items: ContextMenuItem[] = [];
  vi.spyOn(ctx, 'show').mockImplementation((_e, i) => {
    items = i;
  });
  return () => items;
}

describe('groupByAlbum', () => {
  it('groups by album artist + album in order of first appearance', () => {
    const rows = [
      TRACK(1, { album: 'B', albumArtist: 'X' }),
      TRACK(2, { album: 'A', albumArtist: 'X' }),
      TRACK(3, { album: 'B', albumArtist: 'X' }),
    ];
    const groups = groupByAlbum(rows);
    expect(groups.map((g) => g.album)).toEqual(['B', 'A']);
    expect(groups[0].tracks.map((t) => t.id)).toEqual([1, 3]);
    expect(groups[0].totalDurationMs).toBe(2000);
  });

  it('orders tracks 1..N by disc then track number regardless of playlist order', () => {
    const rows = [
      TRACK(1, { discNumber: 1, trackNumber: 3 }),
      TRACK(2, { discNumber: 2, trackNumber: 1 }),
      TRACK(3, { discNumber: 1, trackNumber: 1 }),
      TRACK(4, { discNumber: 1, trackNumber: 2 }),
    ];
    expect(groupByAlbum(rows)[0].tracks.map((t) => t.id)).toEqual([3, 4, 1, 2]);
  });

  it('keeps playlist order for untagged tracks and puts them after numbered ones', () => {
    const rows = [TRACK(1), TRACK(2, { trackNumber: 5 }), TRACK(3)];
    expect(groupByAlbum(rows)[0].tracks.map((t) => t.id)).toEqual([2, 1, 3]);
  });

  it('is case-sensitive like the backend and artwork patching, falling back to artist', () => {
    const rows = [
      TRACK(1, { album: 'Live', albumArtist: null, artist: 'Y' }),
      TRACK(2, { album: 'LIVE', albumArtist: null, artist: 'Y' }),
      TRACK(3, { album: 'Live', albumArtist: null, artist: 'Y' }),
    ];
    const groups = groupByAlbum(rows);
    expect(groups.map((g) => g.tracks.map((t) => t.id))).toEqual([[1, 3], [2]]);
    expect(groups[0].artist).toBe('Y');
  });

  it('treats blank tags as missing', () => {
    const rows = [
      TRACK(1, { albumArtist: '', artist: 'Y' }),
      TRACK(2, { albumArtist: '  ', artist: 'Y' }),
      TRACK(3, { album: '', albumArtist: null, artist: null }),
    ];
    const groups = groupByAlbum(rows);
    expect(groups).toHaveLength(2);
    expect(groups[0].artist).toBe('Y');
    expect(groups[0].tracks).toHaveLength(2);
    expect(groups[1].album).toBe(UNKNOWN_ALBUM);
    expect(groups[1].artist).toBe(UNKNOWN_ARTIST);
  });

  it('keeps a duplicated track twice, as the playlist lists it', () => {
    const rows = [
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(1, { trackNumber: 1 }),
    ];
    const [g] = groupByAlbum(rows);
    expect(g.tracks.map((t) => t.id)).toEqual([1, 1, 2]);
  });

  it('takes artwork and year from whichever track has them', () => {
    const rows = [TRACK(1, { year: null }), TRACK(2, { artworkPath: '/c.jpg', year: 1999 })];
    const [g] = groupByAlbum(rows);
    expect(g.artworkPath).toBe('/c.jpg');
    expect(g.year).toBe(1999);
    expect(g.sampleTrackId).toBe(1);
  });
});

describe('groupByAlbum album-level values', () => {
  it('takes the album rating its tracks carry, never the track ratings, and the latest date added', () => {
    const [g] = groupByAlbum([
      TRACK(1, { rating: 80, albumRating: 0, dateAdded: 100 }),
      TRACK(2, { rating: 100, albumRating: 60, dateAdded: 300 }),
      TRACK(3, { rating: 100, albumRating: 60, dateAdded: null }),
    ]);
    expect(g.rating).toBe(60);
    expect(g.dateAdded).toBe(300);
  });

  it('leaves an album unrated and undated when no track carries either', () => {
    const [g] = groupByAlbum([TRACK(1, { rating: 100 }), TRACK(2, { rating: 80 })]);
    expect(g.rating).toBe(0);
    expect(g.dateAdded).toBeNull();
  });
});

describe('sortAlbums', () => {
  const albums = () =>
    groupByAlbum([
      TRACK(1, {
        album: 'Zebra',
        artist: 'b',
        albumArtist: 'b',
        year: 2001,
        albumRating: 40,
        dateAdded: 5,
      }),
      TRACK(2, {
        album: 'apple',
        artist: 'C',
        albumArtist: 'C',
        year: null,
        albumRating: 0,
        dateAdded: 9,
      }),
      TRACK(3, {
        album: 'Mango',
        artist: 'a',
        albumArtist: 'a',
        year: 1999,
        albumRating: 100,
        dateAdded: null,
      }),
      TRACK(4, {
        album: 'Album 10',
        artist: 'a',
        albumArtist: 'a',
        year: 2001,
        albumRating: 60,
        dateAdded: 7,
      }),
      TRACK(5, {
        album: 'Album 9',
        artist: 'a',
        albumArtist: 'a',
        year: 2001,
        albumRating: 60,
        dateAdded: 7,
      }),
    ]);
  const names = (list: PlaylistAlbum[]) => list.map((a) => a.album);
  const sortedNames = (sort: PlaylistAlbumSort) => names(sortAlbums(albums(), sort));

  it('playlist order is the input order, reversible', () => {
    expect(sortedNames({ key: 'playlist', descending: false })).toEqual([
      'Zebra',
      'apple',
      'Mango',
      'Album 10',
      'Album 9',
    ]);
    expect(sortedNames({ key: 'playlist', descending: true })).toEqual([
      'Album 9',
      'Album 10',
      'Mango',
      'apple',
      'Zebra',
    ]);
  });

  it('name ignores case and orders numbers naturally', () => {
    expect(sortedNames({ key: 'name', descending: false })).toEqual([
      'Album 9',
      'Album 10',
      'apple',
      'Mango',
      'Zebra',
    ]);
    expect(sortedNames({ key: 'name', descending: true })).toEqual([
      'Zebra',
      'Mango',
      'apple',
      'Album 10',
      'Album 9',
    ]);
  });

  it('artist ties keep playlist order', () => {
    expect(sortedNames({ key: 'artist', descending: false })).toEqual([
      'Mango',
      'Album 10',
      'Album 9',
      'Zebra',
      'apple',
    ]);
  });

  it('year puts albums without one last in both directions and keeps ties in playlist order', () => {
    expect(sortedNames({ key: 'year', descending: true })).toEqual([
      'Zebra',
      'Album 10',
      'Album 9',
      'Mango',
      'apple',
    ]);
    expect(sortedNames({ key: 'year', descending: false })).toEqual([
      'Mango',
      'Zebra',
      'Album 10',
      'Album 9',
      'apple',
    ]);
  });

  it('rating treats unrated as missing, not as zero', () => {
    expect(sortedNames({ key: 'rating', descending: false })).toEqual([
      'Zebra',
      'Album 10',
      'Album 9',
      'Mango',
      'apple',
    ]);
    expect(sortedNames({ key: 'rating', descending: true })[0]).toBe('Mango');
    expect(sortedNames({ key: 'rating', descending: true }).at(-1)).toBe('apple');
  });

  it('date added sorts newest first when descending, unknown last', () => {
    expect(sortedNames({ key: 'dateAdded', descending: true })).toEqual([
      'apple',
      'Album 10',
      'Album 9',
      'Zebra',
      'Mango',
    ]);
  });

  it('does not mutate its input', () => {
    const input = albums();
    const before = names(input);
    sortAlbums(input, { key: 'name', descending: true });
    expect(names(input)).toEqual(before);
  });
});

describe('formatRating', () => {
  it('renders stars out of five, trimming whole numbers', () => {
    expect(formatRating(0)).toBe('');
    expect(formatRating(100)).toBe('★ 5');
    expect(formatRating(90)).toBe('★ 4.5');
    expect(formatRating(33)).toBe('★ 1.7');
  });
});

describe('PlaylistAlbumPickerComponent', () => {
  it('orders cards by the UI sort and re-sorts when it changes', () => {
    const { el, fixture, ui } = setup([
      TRACK(1, { album: 'B', year: 2000 }),
      TRACK(2, { album: 'A', year: 2010 }),
    ]);
    const order = () =>
      [...el.querySelectorAll<HTMLElement>('[data-album]')].map((n) => n.dataset['album']);
    expect(order()).toEqual(['Artist\nB', 'Artist\nA']);
    ui.playlistAlbumSort.set({ key: 'name', descending: false });
    fixture.detectChanges();
    expect(order()).toEqual(['Artist\nA', 'Artist\nB']);
    ui.playlistAlbumSort.set({ key: 'year', descending: false });
    fixture.detectChanges();
    expect(order()).toEqual(['Artist\nB', 'Artist\nA']);
  });

  it('shows the album rating on the card only when rated', () => {
    const { el } = setup([
      TRACK(1, { album: 'Rated', albumRating: 90, rating: 20 }),
      TRACK(2, { album: 'Rated', albumRating: 90 }),
      TRACK(3, { album: 'Unrated', rating: 100 }),
    ]);
    const cards = [...el.querySelectorAll('[data-album]')];
    expect(cards[0].querySelector('[data-rating]')?.textContent?.trim()).toBe('· ★ 4.5');
    expect(cards[1].querySelector('[data-rating]')).toBeNull();
  });

  it('renders one card per album', () => {
    const { el } = setup([
      TRACK(1, { album: 'A' }),
      TRACK(2, { album: 'B' }),
      TRACK(3, { album: 'A' }),
    ]);
    expect(el.querySelectorAll('[data-album]')).toHaveLength(2);
  });

  it('shows an empty state, and a search-specific one while a search is active', () => {
    const { el, library, fixture } = setup([]);
    expect(el.textContent).toContain('This playlist is empty');
    library.search.set('zzz');
    fixture.detectChanges();
    expect(el.textContent).toContain('No songs match “zzz”');
  });

  it('select() moves the inspector between albums; exactly one track list renders', () => {
    const { cmp, fixture, el } = setup([TRACK(1, { album: 'A' }), TRACK(2, { album: 'B' })]);
    const [a, b] = cmp.albums();
    expect(cmp.selectedAlbum()?.key).toBe(a.key);
    expect(cmp.isSelected(a)).toBe(true);
    cmp.select(b);
    fixture.detectChanges();
    expect(cmp.isSelected(a)).toBe(false);
    expect(cmp.isSelected(b)).toBe(true);
    expect(el.querySelectorAll('[data-tracks-for]')).toHaveLength(1);
    expect(el.querySelector<HTMLElement>('[data-tracks-for]')?.dataset['tracksFor']).toBe(b.key);
  });

  it('marks exactly one card as selected in the grid', () => {
    const { cmp, fixture, el } = setup([TRACK(1, { album: 'A' }), TRACK(2, { album: 'B' })]);
    const b = cmp.albums()[1];
    cmp.select(b);
    fixture.detectChanges();
    const cards = [...el.querySelectorAll<HTMLElement>('[data-album]')];
    expect(cards).toHaveLength(2);
    const marked = (card: HTMLElement) => ({
      current: card.querySelector('button')?.getAttribute('aria-current'),
      ring: card.querySelector('.mac-card')?.classList.contains('ring-accent') ?? false,
      title: card.querySelector('button')?.getAttribute('title'),
    });
    expect(marked(cards[0])).toEqual({
      current: null,
      ring: false,
      title: 'Show tracks — double-click to play',
    });
    const selected = marked(cards[1]);
    expect(selected.current).toBe('true');
    expect(selected.ring).toBe(true);
    expect(selected.title).toBe(b.album);
    expect(cards[1].querySelector('.text-accent-text')).not.toBeNull();
    expect(cards[0].querySelector('.text-accent-text')).toBeNull();
  });

  it('resets the selection when another playlist opens', async () => {
    const { cmp, fixture, library } = setup([
      TRACK(1, { album: 'Shared' }),
      TRACK(2, { album: 'B' }),
    ]);
    cmp.select(cmp.albums()[1]);
    expect(cmp.selectedAlbum()?.album).toBe('B');
    // The new playlist still contains B, but not first: without the
    // reset the inspector would stick on B instead of starting over.
    library.activePlaylistId.set(7);
    library.tracks.set([
      TRACK(3, { album: 'C', trackNumber: 1 }),
      TRACK(4, { album: 'B', trackNumber: 1 }),
    ]);
    fixture.detectChanges();
    await fixture.whenStable();
    expect(cmp.selectedAlbum()?.album).toBe('C');
  });

  it('returns null and renders no inspector when the playlist is empty', () => {
    const { cmp, el } = setup([]);
    expect(cmp.selectedAlbum()).toBeNull();
    expect(el.querySelectorAll('[data-tracks-for]')).toHaveLength(0);
    expect(el.querySelector('aside')).toBeNull();
  });

  it('falls back to the first album when the selection goes stale', () => {
    const { cmp, library } = setup([TRACK(1, { album: 'A' }), TRACK(2, { album: 'B' })]);
    cmp.select(cmp.albums()[1]);
    library.tracks.set([TRACK(1, { album: 'A' })]);
    expect(cmp.selectedAlbum()?.album).toBe('A');
  });

  it('lists the selected album 1..N, showing only real track numbers', () => {
    const { fixture, el } = setup([
      TRACK(1, { trackNumber: 2, title: 'Second' }),
      TRACK(2, { trackNumber: 1, title: 'First' }),
      TRACK(3, { title: 'Untagged' }),
    ]);
    fixture.detectChanges();
    const rows = [...el.querySelectorAll(':scope [data-tracks-for] li')].map((li) =>
      li.textContent?.replaceAll(/\s+/g, ' ').trim(),
    );
    expect(rows[0]).toContain('1 First');
    expect(rows[1]).toContain('2 Second');
    expect(rows[2]?.startsWith('Untagged')).toBe(true);
  });

  it('highlights the playing track like the all-songs list', () => {
    const { fixture, el, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
    ]);
    playback.currentTrackId.set(2);
    fixture.detectChanges();
    const rows = el.querySelectorAll(':scope [data-tracks-for] li');
    expect(rows[0].classList.contains('text-accent-text')).toBe(false);
    expect(rows[0].getAttribute('aria-current')).toBeNull();
    expect(rows[1].classList.contains('text-accent-text')).toBe(true);
    expect(rows[1].getAttribute('aria-current')).toBe('true');
    expect(rows[1].textContent).toContain('♫');
    expect(rows[1].textContent).not.toMatch(/\b2\b/);
    playback.currentTrackId.set(null);
    fixture.detectChanges();
    expect(el.querySelectorAll(':scope [data-tracks-for] li.text-accent-text')).toHaveLength(0);
  });

  it('marks only the first copy of a duplicated track as current', () => {
    const { fixture, el, playback } = setup([TRACK(7), TRACK(7)]);
    playback.currentTrackId.set(7);
    fixture.detectChanges();
    expect(el.querySelectorAll(':scope [data-tracks-for] li[aria-current="true"]')).toHaveLength(1);
    expect(el.querySelectorAll(':scope [data-tracks-for] li.text-accent-text')).toHaveLength(1);
  });

  it('dims a missing row with opacity so the current colour still shows', () => {
    const { fixture, el, playback } = setup([TRACK(1, { missing: true })]);
    playback.currentTrackId.set(1);
    fixture.detectChanges();
    const row = el.querySelector(':scope [data-tracks-for] li')!;
    expect(row.classList.contains('opacity-50')).toBe(true);
    expect(row.classList.contains('text-accent-text')).toBe(true);
    expect(row.classList.contains('text-text-muted')).toBe(false);
  });

  it('renders a duplicated track twice without a keying error', () => {
    const { fixture, el } = setup([TRACK(1), TRACK(1)]);
    fixture.detectChanges();
    expect(el.querySelectorAll(':scope [data-tracks-for] li')).toHaveLength(2);
  });

  it('formats album totals over an hour with an hour field', () => {
    const { el } = setup([TRACK(1, { durationMs: 3_600_000 }), TRACK(2, { durationMs: 65_000 })]);
    expect(el.textContent).toContain('1:01:05');
  });

  it('recomputes when the playlist rows change', () => {
    const { cmp, library } = setup([TRACK(1, { album: 'A' })]);
    expect(cmp.albums()).toHaveLength(1);
    library.tracks.set([TRACK(1, { album: 'A' }), TRACK(2, { album: 'B' })]);
    expect(cmp.albums()).toHaveLength(2);
  });

  it('a visible card resolves artwork once via a track of the album', () => {
    let resolve!: ReturnType<typeof vi.spyOn>;
    const { cmp } = setup([TRACK(7), TRACK(8)], (library) => {
      resolve = vi.spyOn(library, 'resolveTrackArtwork').mockResolvedValue('/c.jpg');
    });
    // The directive already fired on render; a repeat is a no-op.
    cmp.onCardVisible(cmp.albums()[0]);
    expect(resolve).toHaveBeenCalledTimes(1);
    expect(resolve).toHaveBeenCalledWith(7);
  });

  it('skips artwork lookup for albums that already have it', () => {
    let resolve!: ReturnType<typeof vi.spyOn>;
    setup([TRACK(1, { artworkPath: '/c.jpg' })], (library) => {
      resolve = vi.spyOn(library, 'resolveTrackArtwork').mockResolvedValue('/c.jpg');
    });
    expect(resolve).not.toHaveBeenCalled();
  });

  it('caps concurrent artwork lookups at four and drains as they settle', async () => {
    const pending: (() => void)[] = [];
    let resolve!: ReturnType<typeof vi.spyOn>;
    setup(
      Array.from({ length: 6 }, (_, i) => TRACK(i + 1, { album: `A${i}` })),
      (library) => {
        resolve = vi.spyOn(library, 'resolveTrackArtwork').mockImplementation(
          () =>
            new Promise<string | null>((r) => {
              pending.push(() => r(null));
            }),
        );
      },
    );
    expect(resolve).toHaveBeenCalledTimes(4);
    pending[0]();
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(resolve).toHaveBeenCalledTimes(5);
  });

  it('a failed artwork lookup is retried on the next visibility', async () => {
    let resolve!: ReturnType<typeof vi.spyOn>;
    const { cmp } = setup([TRACK(1)], (library) => {
      resolve = vi
        .spyOn(library, 'resolveTrackArtwork')
        .mockRejectedValueOnce(new Error('io'))
        .mockResolvedValue(null);
    });
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    cmp.onCardVisible(cmp.albums()[0]);
    expect(resolve).toHaveBeenCalledTimes(2);
  });

  it('coverUrl converts a path and passes null through', () => {
    const { cmp } = setup([]);
    expect(cmp.coverUrl('/c.jpg')).toBe('asset:///c.jpg');
    expect(cmp.coverUrl(null)).toBeNull();
  });

  it('double-clicking a track plays it and queues the rest of the card after it', async () => {
    const { fixture, el, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    fixture.detectChanges();
    el.querySelectorAll(':scope [data-tracks-for] li')[1].dispatchEvent(new MouseEvent('dblclick'));
    await fixture.whenStable();
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('single-clicking a card only selects, never plays', async () => {
    const { fixture, el, playback } = setup([
      TRACK(1, { album: 'A', trackNumber: 1 }),
      TRACK(2, { album: 'B', trackNumber: 1 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    el.querySelectorAll<HTMLElement>(':scope [data-album] button')[1].dispatchEvent(
      new MouseEvent('click'),
    );
    fixture.detectChanges();
    await fixture.whenStable();
    expect(didPlay).not.toHaveBeenCalled();
    expect(el.querySelector<HTMLElement>('[data-tracks-for]')?.dataset['tracksFor']).toBe(
      'Artist\nB',
    );
  });

  it('double-clicking a card plays that album', async () => {
    const { fixture, el, playback } = setup([
      TRACK(1, { album: 'A', trackNumber: 1 }),
      TRACK(2, { album: 'B', trackNumber: 1 }),
      TRACK(3, { album: 'B', trackNumber: 2 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    el.querySelectorAll(':scope [data-album] button')[1].dispatchEvent(new MouseEvent('dblclick'));
    await fixture.whenStable();
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('Enter on a track row plays it like double-click', async () => {
    const { fixture, el, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    fixture.detectChanges();
    el.querySelectorAll(':scope [data-tracks-for] li')[1].dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter' }),
    );
    await fixture.whenStable();
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('the inspector Add to queue button enqueues the shown album', () => {
    const { cmp, fixture, el, playback } = setup([
      TRACK(1, { album: 'A', trackNumber: 1 }),
      TRACK(2, { album: 'B', trackNumber: 1 }),
      TRACK(3, { album: 'B', trackNumber: 2 }),
    ]);
    cmp.select(cmp.albums()[1]);
    fixture.detectChanges();
    const buttons = [...el.querySelectorAll<HTMLButtonElement>(':scope aside button')];
    buttons.find((b) => b.textContent?.includes('Add to queue'))!.click();
    expect(playback.queue().map((t) => t.id)).toEqual([2, 3]);
  });

  it('the inspector Play button plays the first track and queues the tail', async () => {
    const { cmp, fixture, el, playback } = setup([
      TRACK(1, { album: 'A', trackNumber: 1 }),
      TRACK(2, { album: 'B', trackNumber: 1 }),
      TRACK(3, { album: 'B', trackNumber: 2 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    cmp.select(cmp.albums()[1]);
    fixture.detectChanges();
    const buttons = [...el.querySelectorAll<HTMLButtonElement>(':scope aside button')];
    buttons.find((b) => b.textContent?.trim() === 'Play')!.click();
    await fixture.whenStable();
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('queueAlbum re-reads the card so a refresh before the click drops removed rows', () => {
    const { cmp, library, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    const [stale] = cmp.albums();
    library.tracks.set([TRACK(1, { trackNumber: 1 }), TRACK(3, { trackNumber: 3 })]);
    cmp.queueAlbum(stale);
    expect(playback.queue().map((t) => t.id)).toEqual([1, 3]);
  });

  it('playNextAlbum lines up the fresh tracks ahead of the queue', () => {
    const { cmp, playback } = setup([TRACK(1, { trackNumber: 1 }), TRACK(2, { trackNumber: 2 })]);
    playback.queue.set([TRACK(99, { album: 'Other' })]);
    cmp.playNextAlbum(cmp.albums()[0]);
    expect(playback.queue().map((t) => t.id)).toEqual([1, 2, 99]);
  });

  it('playFrom with a fully-removed album plays nothing and queues nothing', async () => {
    const { cmp, library, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    const [stale] = cmp.albums();
    const staleRow = stale.tracks[0];
    library.tracks.set([]);
    await cmp.playFrom(stale, staleRow);
    expect(didPlay).not.toHaveBeenCalled();
    expect(playback.queue()).toEqual([]);
  });

  it('queueing a fully-removed album queues nothing', () => {
    const { cmp, library, playback } = setup([
      TRACK(1, { album: 'A', trackNumber: 1 }),
      TRACK(2, { album: 'B', trackNumber: 1 }),
    ]);
    const staleB = cmp.albums()[1];
    // B regroups away entirely (e.g. a narrowing search); the key is gone.
    library.tracks.set([TRACK(1, { album: 'A', trackNumber: 1 })]);
    cmp.queueAlbum(staleB);
    cmp.playNextAlbum(staleB);
    expect(playback.queue()).toEqual([]);
  });

  it('playFrom puts the card tail ahead of the queue and drops its own stale entries', async () => {
    const { cmp, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    vi.spyOn(playback, 'play').mockResolvedValue(true);
    playback.queue.set([TRACK(99, { album: 'Other' })]);
    const [album] = cmp.albums();
    await cmp.playFrom(album, album.tracks[0]);
    expect(playback.queue().map((t) => t.id)).toEqual([2, 3, 99]);
    // Re-picking a later row replaces the earlier tail instead of appending.
    await cmp.playFrom(album, album.tracks[1]);
    expect(playback.queue().map((t) => t.id)).toEqual([3, 99]);
  });

  it('playFrom anchors on the exact row, so a duplicated track queues from its own copy', async () => {
    const { cmp, playback } = setup([TRACK(10), TRACK(42), TRACK(11), TRACK(42), TRACK(12)]);
    vi.spyOn(playback, 'play').mockResolvedValue(true);
    const [album] = cmp.albums();
    await cmp.playFrom(album, album.tracks[3]);
    expect(playback.queue().map((t) => t.id)).toEqual([12]);
  });

  it('playFrom queues nothing when the row fails to start', async () => {
    const { cmp, playback } = setup([TRACK(1), TRACK(2)]);
    vi.spyOn(playback, 'play').mockResolvedValue(false);
    const [album] = cmp.albums();
    await cmp.playFrom(album, album.tracks[0]);
    expect(playback.queue()).toEqual([]);
  });

  it('playFrom re-reads the card so a menu opened before a refresh does not queue removed rows', async () => {
    const { cmp, library, playback } = setup([TRACK(1), TRACK(2), TRACK(3)]);
    vi.spyOn(playback, 'play').mockResolvedValue(true);
    const [stale] = cmp.albums();
    library.tracks.set([TRACK(1), TRACK(3)]);
    await cmp.playFrom(stale, stale.tracks[0]);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('playAlbum plays the first track and queues the rest in card order', async () => {
    const { cmp, playback } = setup([
      TRACK(1, { trackNumber: 2 }),
      TRACK(2, { trackNumber: 1 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    await cmp.playAlbum(cmp.albums()[0]);
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([1, 3]);
  });

  it('album context menu offers play / queue / play next over the album slice', async () => {
    const { cmp, ctx, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
    ]);
    const items = captureMenu(ctx);
    playback.queue.set([TRACK(99, { album: 'Other' })]);
    cmp.onAlbumContextMenu(cmp.albums()[0], new MouseEvent('contextmenu'));
    expect(items().map((i) => i.label)).toEqual([
      'Play album (2)',
      'Add album to queue',
      'Play album next',
    ]);
    await items()[1].action?.();
    expect(playback.queue().map((t) => t.id)).toEqual([99, 1, 2]);
    await items()[2].action?.();
    expect(playback.queue().map((t) => t.id)).toEqual([1, 2, 99, 1, 2]);
  });

  it('track context menu Play lines up the rest of the card like double-click', async () => {
    const { cmp, ctx, playback } = setup([
      TRACK(1, { trackNumber: 1 }),
      TRACK(2, { trackNumber: 2 }),
      TRACK(3, { trackNumber: 3 }),
    ]);
    const items = captureMenu(ctx);
    const didPlay = vi.spyOn(playback, 'play').mockResolvedValue(true);
    const [album] = cmp.albums();
    cmp.onTrackContextMenu(album, album.tracks[1], new MouseEvent('contextmenu'));
    await items()[0].action?.();
    expect(didPlay).toHaveBeenCalledWith(2);
    expect(playback.queue().map((t) => t.id)).toEqual([3]);
  });

  it('track context menu has Get Info… and Show in Files, no playlist removal for the library', async () => {
    const { cmp, ctx, ui, stub } = setup([TRACK(9)]);
    const items = captureMenu(ctx);
    cmp.onTrackContextMenu(cmp.albums()[0], TRACK(9), new MouseEvent('contextmenu'));
    const labels = items().map((i) => i.label);
    expect(labels).toEqual([
      'Play',
      'Add to queue',
      'Play next',
      '---',
      'Get Info…',
      'Show in Files',
    ]);
    await items()[4].action?.();
    expect(ui.trackInfo()).toEqual({ trackId: 9 });
    await items()[5].action?.();
    expect(stub.invoke).toHaveBeenCalledWith('show_in_files', { trackId: 9 });
  });

  it('offers Remove from Playlist only for an open, unsynced regular playlist', async () => {
    const { cmp, ctx, library } = setup([TRACK(9)]);
    const items = captureMenu(ctx);
    const remove = vi.spyOn(library, 'removeTracksFromPlaylist').mockResolvedValue();

    library.playlists.set([PLAYLIST({ synced: true })]);
    library.activePlaylistId.set(3);
    cmp.onTrackContextMenu(cmp.albums()[0], TRACK(9), new MouseEvent('contextmenu'));
    expect(items().map((i) => i.label)).not.toContain('Remove from Playlist');

    library.playlists.set([PLAYLIST({ kind: 'smart' })]);
    cmp.onTrackContextMenu(cmp.albums()[0], TRACK(9), new MouseEvent('contextmenu'));
    expect(items().map((i) => i.label)).not.toContain('Remove from Playlist');

    library.playlists.set([PLAYLIST()]);
    cmp.onTrackContextMenu(cmp.albums()[0], TRACK(9), new MouseEvent('contextmenu'));
    const item = items().find((i) => i.label === 'Remove from Playlist');
    expect(item).toBeDefined();
    await item?.action?.();
    expect(remove).toHaveBeenCalledWith(3, [9]);
  });
});

describe('PlaylistAlbumPickerComponent text selection', () => {
  it('suppresses selection on the picker chrome', () => {
    const { el } = setup([TRACK(1)]);
    const root = el.querySelector('[data-testid="playlist-picker"]');
    expect(root?.classList.contains('mac-select-none')).toBe(true);
  });
});

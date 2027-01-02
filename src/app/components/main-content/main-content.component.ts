import { Component, OnDestroy, computed, inject, ChangeDetectionStrategy } from '@angular/core';
import { LibraryService } from '../../services/library.service';
import {
  LibraryView,
  PLAYLIST_ALBUM_SORT_KEYS,
  PlaylistAlbumSortKey,
  PlaylistView,
  UiService,
  isDescendingByDefault,
  doesFilterLibrary,
} from '../../services/ui.service';
import { AlbumGridViewComponent } from '../album-grid-view/album-grid-view.component';
import { ArtistSplitViewComponent } from '../artist-split-view/artist-split-view.component';
import { ColumnBrowserComponent } from '../column-browser/column-browser.component';
import { NewReleasesViewComponent } from '../new-releases-view/new-releases-view.component';
import { PlaylistAlbumPickerComponent } from '../playlist-album-picker/playlist-album-picker.component';
import { QueueViewComponent } from '../queue-view/queue-view.component';
import { TrackListViewComponent } from '../track-list-view/track-list-view.component';
import { RovingFocusDirective } from '../../directives/roving-focus.directive';

@Component({
  selector: 'app-main-content',
  imports: [
    AlbumGridViewComponent,
    ArtistSplitViewComponent,
    ColumnBrowserComponent,
    NewReleasesViewComponent,
    PlaylistAlbumPickerComponent,
    QueueViewComponent,
    TrackListViewComponent,
    RovingFocusDirective,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './main-content.component.html',
})
export class MainContentComponent implements OnDestroy {
  private searchTimer: ReturnType<typeof setTimeout> | null = null;

  protected readonly ui = inject(UiService);
  protected readonly library = inject(LibraryService);
  protected readonly viewMode = this.ui.libraryView;
  protected readonly modes: readonly LibraryView[] = ['tracks', 'albums', 'artists'] as const;
  protected readonly playlistModes: readonly PlaylistView[] = ['albums', 'songs'] as const;
  protected readonly albumSortKeys = PLAYLIST_ALBUM_SORT_KEYS;
  protected readonly albumSortLabels: Record<PlaylistAlbumSortKey, string> = {
    playlist: 'Playlist order',
    name: 'Album',
    artist: 'Artist',
    year: 'Year',
    rating: 'Rating',
    dateAdded: 'Date added',
  };

  /**
  An open playlist in its per-album presentation.
  */
  protected readonly showPicker = computed(this.#computeShowPicker.bind(this));

  /**
  The flat list: a playlist's "songs" view or the library's "tracks" view.
  */
  protected readonly showTrackList = computed(this.#computeShowTrackList.bind(this));

  /**
  The live playback queue, browsed from the sidebar's Queue row.
  */
  protected readonly showQueue = computed(this.#computeShowQueue.bind(this));

  /**
  Whether the search box filters what is shown. It searches the
  library, so in the queue and the releases feed it would only refilter
  a hidden list.
  */
  protected readonly searchApplies = computed(this.#computeSearchApplies.bind(this));

  /**
  The "New From Your Artists" feed, from the sidebar's New Releases row.
  */
  protected readonly showReleases = computed(this.#computeShowReleases.bind(this));

  #computeSearchApplies(): boolean {
    return this.library.hasActivePlaylist() || doesFilterLibrary(this.viewMode());
  }

  #computeShowPicker(): boolean {
    return this.library.hasActivePlaylist() && this.ui.playlistView() === 'albums';
  }

  #computeShowTrackList(): boolean {
    return this.library.hasActivePlaylist()
      ? this.ui.playlistView() === 'songs'
      : this.viewMode() === 'tracks';
  }

  #computeShowQueue(): boolean {
    return !this.library.hasActivePlaylist() && this.viewMode() === 'queue';
  }

  #computeShowReleases(): boolean {
    return !this.library.hasActivePlaylist() && this.viewMode() === 'releases';
  }

  /**
  The device view replaces this component rather than nesting inside
  it, so switching to a device destroys it. A pending search debounce
  would otherwise fire afterwards and refresh a list nothing is
  showing.
  */
  ngOnDestroy(): void {
    if (this.searchTimer !== null) clearTimeout(this.searchTimer);
    this.searchTimer = null;
  }

  /**
  The segmented control always addresses the whole library, so
  picking a mode leaves any active playlist. Switching to "tracks"
  needs an explicit reload because the track list only fetches on
  mount and the view may already be 'tracks'.
  */
  protected setMode(mode: LibraryView): void {
    const hasPlaylist = this.library.hasActivePlaylist();
    this.library.activePlaylistId.set(null);
    this.ui.setLibraryView(mode);
    if (hasPlaylist && (mode === 'tracks' || mode === 'queue')) {
      void this.ui.guard(this.library.refreshTracks());
    }
  }

  /**
  Switch how the open playlist is presented; the rows are shared.
  */
  protected setPlaylistMode(mode: PlaylistView): void {
    this.ui.playlistView.set(mode);
  }

  /**
  A new key starts in its natural direction; see `isDescendingByDefault`.
  */
  protected setAlbumSortKey(event: Event): void {
    const key = (event.target as HTMLSelectElement).value as PlaylistAlbumSortKey;
    if (!this.albumSortKeys.includes(key)) return;
    this.ui.playlistAlbumSort.set({ key, descending: isDescendingByDefault(key) });
  }

  protected toggleAlbumSortDirection(): void {
    this.ui.playlistAlbumSort.update((s) => ({ ...s, descending: !s.descending }));
  }

  protected toggleBrowser(): void {
    // The browser filters the library list, not the queue or the feed.
    if (!doesFilterLibrary(this.viewMode())) return;
    this.ui.columnBrowserOpen.update((v) => !v);
  }

  /**
  Debounce search-box input by 200ms before re-running list_tracks.
  Avoids a query per keystroke while still feeling instant.
  */
  protected onSearchInput(event: Event): void {
    const value = (event.target as HTMLInputElement).value;
    this.library.setSearch(value);
    if (this.searchTimer !== null) clearTimeout(this.searchTimer);
    this.searchTimer = setTimeout(() => {
      void this.ui.guard(this.library.refreshTracks());
      this.searchTimer = null;
    }, 200);
  }

  protected clearSearch(): void {
    this.library.setSearch('');
    void this.ui.guard(this.library.refreshTracks());
  }
}

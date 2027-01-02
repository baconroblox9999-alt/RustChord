import type {
  SpotifyAlbumData,
  SpotifyArtistData,
  SpotifyBrowseCategory,
  SpotifyHome,
  SpotifyPlaylist,
  SpotifySearchData,
  SpotifyTrack,
} from '@bitchord/shared/bridge';
import { best, type MatchCandidate } from '@/data/match/trackMatcher';
import { searchSongs } from '@/data/music/api';
import type { Track } from '@/data/music/types';
import { getBridge } from '@/extension/bridge';

/**
 * Spotify through the extension (prompt §7.1): the library, a playlist's
 * tracks, and matching each one to its YouTube Music song. Ports
 * SpotifyLibrary.kt's paging and SpotifyImporter.matchTrack.
 */

export const LIKED_ID = 'liked';

function bridge() {
  const b = getBridge();
  if (!b) throw new Error('The BitChord extension is not installed');
  return b;
}

/** Every playlist in the library, Liked Songs first, however many pages it takes. */
export async function fetchSpotifyPlaylists(): Promise<SpotifyPlaylist[]> {
  const out: SpotifyPlaylist[] = [];
  for (let offset = 0; ; ) {
    const page = await bridge().call('spotify.playlists', { offset }, { timeoutMs: 30_000 });
    out.push(...page.items);
    offset += page.raw;
    if (page.raw === 0 || offset >= page.total) break;
  }
  return out;
}

export function fetchSpotifyPlaylistInfo(playlistId: string) {
  return bridge().call('spotify.playlist', { playlistId }, { timeoutMs: 30_000 });
}

/** One page of a playlist's tracks, without draining the rest of a long list. */
export function fetchSpotifyTrackPage(playlistId: string, offset = 0) {
  return bridge().call('spotify.tracks', { playlistId, offset }, { timeoutMs: 30_000 });
}

/** Spotify's own search for [query], as Spotify tracks (matched to YouTube Music before playing). */
export function fetchSpotifySearchTracks(query: string) {
  return bridge().call('spotify.searchTracks', { query }, { timeoutMs: 20_000 });
}

function localTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

/** Spotify's localized music Home feed: shelves of playlists, albums, artists and songs. */
export function fetchSpotifyHome() {
  return bridge().call('spotify.home', { timeZone: localTimeZone() }, { timeoutMs: 30_000 });
}

/** Spotify's full search: top result, songs, artists, albums and playlists. */
export function fetchSpotifySearch(query: string) {
  return bridge().call('spotify.search', { query }, { timeoutMs: 25_000 });
}

export function fetchSpotifyAlbum(albumId: string) {
  return bridge().call('spotify.album', { albumId }, { timeoutMs: 30_000 });
}

export function fetchSpotifyArtist(artistId: string) {
  return bridge().call('spotify.artist', { artistId }, { timeoutMs: 30_000 });
}

/** Spotify's real "Browse all" categories for the search landing page. */
export function fetchSpotifyBrowseAll() {
  return bridge().call('spotify.browseAll', {}, { timeoutMs: 30_000 });
}

/** Every track of a playlist; [onPage] gets the running list after each page, so a long one fills in. */
export async function fetchSpotifyTracks(playlistId: string, onPage: (soFar: SpotifyTrack[], total: number) => void): Promise<SpotifyTrack[]> {
  const out: SpotifyTrack[] = [];
  for (let offset = 0; ; ) {
    const page = await bridge().call('spotify.tracks', { playlistId, offset }, { timeoutMs: 30_000 });
    out.push(...page.items);
    offset += page.raw;
    onPage([...out], page.total);
    if (page.raw === 0 || offset >= page.total) break;
  }
  return out;
}

/** A Spotify row as a list row, before its YouTube Music version is known. */
export function pendingTrack(track: SpotifyTrack, unavailable: 'matching' | 'missing' = 'matching'): Track {
  return {
    videoId: `spotify:${track.id}`,
    title: track.title,
    artists: track.artist ? track.artist.split(', ').map((name) => ({ name, id: null })) : [],
    album: track.album ? { name: track.album, id: null } : null,
    durationSec: track.durationMs > 0 ? Math.round(track.durationMs / 1000) : null,
    explicit: false,
    thumbnail: track.imageUrl,
    index: null,
    plays: null,
    unavailable,
  };
}

export function candidateOf(track: Track): MatchCandidate {
  return {
    title: track.title,
    artist: track.artists.map((a) => a.name).join(', '),
    durationSec: track.durationSec,
    album: track.album?.name ?? null,
    explicit: track.explicit,
  };
}

const matched = new Map<string, Promise<Track | null>>();

/** YouTube Music song lookups in flight at once, shared by Home, Search and playlist pages. */
const MATCH_CONCURRENCY = 4;
let matchActive = 0;
const matchWaiters: (() => void)[] = [];

function acquireMatchSlot(): Promise<void> {
  if (matchActive < MATCH_CONCURRENCY) {
    matchActive++;
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    matchWaiters.push(() => {
      matchActive++;
      resolve();
    });
  });
}

function releaseMatchSlot(): void {
  matchActive--;
  const next = matchWaiters.shift();
  if (next) next();
}

/**
 * The YouTube Music song that is [track], or null if there is no confident
 * match: only a candidate the matcher accepts by title, artist, length and
 * album counts. An unrelated first search hit is never substituted, so rows
 * that aren't on YouTube Music show as missing instead of playing junk. Calls
 * for the same Spotify track share one lookup, and all callers share a small
 * concurrency budget so Home's shelves don't flood YouTube Music at once.
 */
export function matchToYouTube(track: SpotifyTrack): Promise<Track | null> {
  const cached = matched.get(track.id);
  if (cached) return cached;
  const job = (async (): Promise<Track | null> => {
    await acquireMatchSlot();
    try {
      const query = [track.title, track.artist].filter((s) => s.trim()).join(' ');
      const candidates = await searchSongs(query);
      const target = {
        title: track.title,
        artist: track.artist,
        durationSec: track.durationMs > 0 ? Math.round(track.durationMs / 1000) : null,
        album: track.album,
      };
      const scored = best(candidates.map((c) => ({ ...candidateOf(c), track: c })), target);
      const found = scored?.track ?? null;
      return found ? { ...found, thumbnail: found.thumbnail ?? track.imageUrl } : null;
    } finally {
      releaseMatchSlot();
    }
  })();
  matched.set(track.id, job);
  // A transient search failure must not poison the cache: let a retry look again.
  job.catch(() => matched.delete(track.id));
  return job;
}

// ---- Canvas (SpotifyCanvas / DesktopSpotifyCanvas) ---------------------------------

const canvases = new Map<string, string | null>();

/**
 * The looping clip Spotify shows behind [track], or null. The Spotify
 * counterpart is found with the same matcher, so a cover or a remix never
 * lends its canvas to the original.
 */
export async function fetchCanvas(track: { videoId: string; title: string; artist: string; durationSec: number }): Promise<string | null> {
  if (canvases.has(track.videoId)) return canvases.get(track.videoId)!;
  const hits = await bridge().call('spotify.searchTracks', { query: `${track.title} ${track.artist}` }, { timeoutMs: 20_000 });
  const pick = best(
    hits.map((h) => ({
      title: h.title,
      artist: h.artist,
      durationSec: h.durationMs > 0 ? Math.round(h.durationMs / 1000) : null,
      album: h.album,
      id: h.id,
    })),
    { title: track.title, artist: track.artist, durationSec: track.durationSec > 0 ? Math.round(track.durationSec) : null },
  );
  const url = pick ? (await bridge().call('spotify.canvas', { trackId: pick.id }, { timeoutMs: 20_000 })).url : null;
  canvases.set(track.videoId, url);
  if (canvases.size > 200) canvases.delete(canvases.keys().next().value!);
  return url;
}

import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { SpotifyCard, SpotifyHomeSection, SpotifyPlaylist, SpotifyTrack } from '@bitchord/shared/bridge';
import type { MusicItem, Shelf, Track } from '@/data/music/types';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';
import { fetchSpotifyHome } from './api';
import { useMatchedSpotifyTracks } from './search';

/**
 * Spotify's Home, shelf for shelf, in BitChord's own shelf layout: the account's
 * real Spotify recommendations (localized to the account), with Spotify's own
 * titles, cover art, artist circles and album squares. A song shelf, when
 * Spotify sends one, is resolved to YouTube Music matches before it appears;
 * playback stays YouTube Music throughout.
 */

/** A Spotify library playlist as a shelf card in BitChord's layout. */
export function spotifyPlaylistItem(p: SpotifyPlaylist): MusicItem {
  return {
    kind: 'spotify-playlist',
    id: p.id,
    title: p.name,
    subtitle: p.owner ? `Spotify Playlist • ${p.owner}` : 'Spotify Playlist',
    artists: [],
    album: null,
    thumbnail: p.imageUrl,
    wide: false,
    durationSec: null,
    explicit: false,
  };
}

/** A Spotify card (playlist, album, artist) as a BitChord shelf item; null for a track card. */
export function spotifyCardItem(card: SpotifyCard): MusicItem | null {
  if (card.kind === 'track') return null;
  const kind = card.kind === 'playlist' ? 'spotify-playlist' : card.kind === 'album' ? 'spotify-album' : 'spotify-artist';
  const fallback = card.kind === 'playlist' ? 'Spotify Playlist' : card.kind === 'album' ? 'Album' : 'Artist';
  return {
    kind,
    id: card.id,
    title: card.name,
    subtitle: card.subtitle?.trim() || fallback,
    artists: [],
    album: null,
    thumbnail: card.imageUrl,
    wide: false,
    durationSec: null,
    explicit: false,
  };
}

function shelfFromTracks(title: string, tracks: Track[]): Shelf {
  return {
    title,
    strapline: 'From Spotify',
    layout: 'tracks',
    items: tracks.map((t) => ({
      kind: 'song' as const,
      id: t.videoId,
      title: t.title,
      subtitle: t.artists.map((a) => a.name).join(', '),
      artists: t.artists,
      album: t.album,
      thumbnail: t.thumbnail,
      wide: t.video ?? false,
      durationSec: t.durationSec,
      explicit: t.explicit,
    })),
    seeAll: null,
  };
}

/** Track cards of every track-layout section, in order. */
function tracksOf(sections: SpotifyHomeSection[]): SpotifyTrack[] {
  return sections
    .filter((section) => section.layout === 'tracks')
    .flatMap((section) => section.items.map((item) => item.track).filter((t): t is SpotifyTrack => !!t));
}

export interface SpotifyHomeState {
  greeting: string | null;
  shelves: Shelf[];
  loading: boolean;
  error: unknown;
  retry: () => void;
}

export function useSpotifyHomeShelves(enabled: boolean): SpotifyHomeState {
  const signedIn = useSpotifySignedIn();
  const active = enabled && signedIn;
  const query = useQuery({
    queryKey: ['spotify', 'data', 'home'],
    queryFn: fetchSpotifyHome,
    enabled: active,
    staleTime: 5 * 60_000,
  });
  const data = query.data;
  const source = useMemo(() => (data ? tracksOf(data.sections) : []), [data]);
  const matched = useMatchedSpotifyTracks(active && source.length ? source : undefined);

  const shelves: Shelf[] = [];
  if (active && data) {
    let trackOffset = 0;
    for (const section of data.sections) {
      if (section.layout === 'tracks') {
        const count = section.items.filter((item) => !!item.track).length;
        const rows = matched.slice(trackOffset, trackOffset + count).filter((track) => !track.unavailable);
        trackOffset += count;
        if (rows.length) shelves.push(shelfFromTracks(section.title, rows));
        continue;
      }
      const items = section.items
        .map(spotifyCardItem)
        .filter((item): item is MusicItem => !!item);
      if (!items.length) continue;
      shelves.push({
        title: section.title,
        strapline: 'From Spotify',
        layout: section.layout,
        items,
        seeAll: null,
      });
    }
  }
  return {
    greeting: data?.greeting ?? null,
    shelves,
    loading: active && query.isPending,
    error: active && query.isError && !query.data ? query.error : null,
    retry: () => void query.refetch(),
  };
}

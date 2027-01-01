import { useQuery } from '@tanstack/react-query';
import type { SpotifyPlaylist } from '@bitchord/shared/bridge';
import type { MusicItem, Shelf } from '@/data/music/types';
import { fetchSpotifyPlaylists, fetchSpotifyTracks, pendingTrack } from './api';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';

/**
 * Spotify shelves for Home/Search, in BitChord's own shelf layout: the
 * account's playlists (Liked Songs first, as the bridge returns them)
 * plus the first tracks of the top playlist, matched to YouTube Music
 * later by the playlist page. Playback stays YouTube Music throughout.
 */

function playlistItem(p: SpotifyPlaylist): MusicItem {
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

export function useSpotifyHomeShelves(enabled: boolean): Shelf[] {
  const signedIn = useSpotifySignedIn();
  const playlists = useQuery({
    queryKey: ['spotify', 'data', 'playlists'],
    queryFn: fetchSpotifyPlaylists,
    enabled: enabled && signedIn,
    staleTime: 5 * 60_000,
  });
  const topPlaylist = playlists.data?.[0];
  const topTracks = useQuery({
    queryKey: ['spotify', 'data', 'home-tracks', topPlaylist?.id ?? ''],
    queryFn: () => fetchSpotifyTracks(topPlaylist!.id, () => undefined),
    enabled: enabled && signedIn && !!topPlaylist,
    staleTime: 5 * 60_000,
  });

  if (!enabled || !signedIn || !playlists.data?.length) return [];

  const shelves: Shelf[] = [];
  if (topTracks.data?.length) {
    const items = topTracks.data.slice(0, 8).map((t) => {
      const pending = pendingTrack(t);
      return {
        kind: 'song' as const,
        id: pending.videoId,
        title: pending.title,
        subtitle: pending.artists.map((a) => a.name).join(', '),
        artists: pending.artists,
        album: pending.album,
        thumbnail: pending.thumbnail,
        wide: false,
        durationSec: pending.durationSec,
        explicit: false,
      };
    });
    shelves.push({ title: 'Spotify top tracks', strapline: 'From Spotify', layout: 'tracks', items, seeAll: null });
  }
  shelves.push({
    title: 'Your Spotify playlists',
    strapline: 'From Spotify',
    layout: 'square',
    items: playlists.data.slice(0, 12).map(playlistItem),
    seeAll: null,
  });
  return shelves;
}

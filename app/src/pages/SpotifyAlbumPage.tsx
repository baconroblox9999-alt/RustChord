import { useParams } from 'react-router';
import { DetailHeader } from '@/components/music/DetailHeader';
import { playList, shuffleList } from '@/components/music/play';
import { EmptyState, LoadError, NeedsExtension } from '@/components/music/States';
import { TrackList } from '@/components/music/TrackList';
import type { HeaderInfo } from '@/data/music/types';
import { useSpotifyAlbum } from '@/data/spotify/queries';
import { useMatchedSpotifyTracks } from '@/data/spotify/search';
import { useExtension } from '@/extension/useExtension';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';
import { useArtworkColor } from '@/lib/artworkColor';
import { usePageTint } from '@/lib/usePageTint';
import { PlaylistSkeleton } from '@/skeletons/PageSkeletons';
import { detailFooter } from './pageStyles';

function albumTypeLabel(type: string | null): string {
  switch ((type ?? '').toUpperCase()) {
    case 'SINGLE':
      return 'Single';
    case 'EP':
      return 'EP';
    case 'COMPILATION':
      return 'Compilation';
    default:
      return 'Album';
  }
}

/**
 * A Spotify album as an ordinary album page: Spotify's own track list, each
 * row swapped for its YouTube Music match as the lookup finishes. Playback
 * streams the matched YouTube Music song.
 */
export default function SpotifyAlbumPage() {
  const id = decodeURIComponent(useParams().id ?? '');
  const extension = useExtension();
  const signedIn = useSpotifySignedIn();
  const album = useSpotifyAlbum(id);
  const rows = useMatchedSpotifyTracks(signedIn ? album.data?.tracks : undefined);
  usePageTint(useArtworkColor(album.data?.imageUrl));

  if (extension.state === 'missing') return <NeedsExtension what="Spotify albums" />;
  if (!signedIn) return <EmptyState title="Sign in to Spotify" detail="Open Spotify in the sidebar to connect your account." />;
  if (album.isError && !album.data) return <LoadError error={album.error} onRetry={() => void album.refetch()} />;
  if (!album.data) return <PlaylistSkeleton />;

  const info = album.data;
  const playable = rows.filter((t) => !t.unavailable);
  const missing = rows.filter((t) => t.unavailable === 'missing').length;
  const meta = [
    `${info.total} ${info.total === 1 ? 'song' : 'songs'}`,
    info.year ? String(info.year) : null,
    missing > 0 ? `${missing} not on YouTube Music` : null,
  ]
    .filter(Boolean)
    .join(' • ');
  const headerInfo: HeaderInfo = {
    title: info.name,
    subtitle: albumTypeLabel(info.albumType),
    meta,
    description: null,
    thumbnail: info.imageUrl,
    artists: info.artist ? [{ name: info.artist, id: null }] : [],
    explicit: false,
    library: null,
  };
  const context = {
    source: { title: info.name, type: 'album' as const, id: `spotify:album:${id}` },
    fallbackArtwork: info.imageUrl,
    fallbackArtists: headerInfo.artists,
  };

  return (
    <>
      <DetailHeader
        info={headerInfo}
        source={context.source}
        canPlay={playable.length > 0}
        onPlay={() => playList(playable, 0, context)}
        onShuffle={() => shuffleList(playable, context)}
      />
      <TrackList
        tracks={rows}
        variant="playlist"
        fallbackArtwork={info.imageUrl}
        fallbackArtists={headerInfo.artists}
        source={context.source}
      />
      <footer className={detailFooter}>
        <p>From Spotify. Songs are matched to YouTube Music by title, artist and length.</p>
      </footer>
    </>
  );
}

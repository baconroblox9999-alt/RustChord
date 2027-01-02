import { Shuffle } from 'lucide-react';
import { useParams } from 'react-router';
import { BackButton } from '@/components/BackButton';
import { PlayIcon } from '@/components/icons/Transport';
import { Artwork } from '@/components/music/Artwork';
import { detailButton } from '@/components/music/DetailHeader';
import { playList, shuffleList } from '@/components/music/play';
import { Shelves } from '@/components/music/ShelfView';
import { EmptyState, LoadError, NeedsExtension } from '@/components/music/States';
import { TrackList } from '@/components/music/TrackList';
import type { MusicItem, Shelf } from '@/data/music/types';
import { useSpotifyArtist } from '@/data/spotify/queries';
import { useMatchedSpotifyTracks } from '@/data/spotify/search';
import { useExtension } from '@/extension/useExtension';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';
import { useArtworkColor } from '@/lib/artworkColor';
import { usePageTint } from '@/lib/usePageTint';
import { ArtistSkeleton } from '@/skeletons/PageSkeletons';
import { detailFooter } from './pageStyles';

/**
 * A Spotify artist: avatar, name, top songs (matched to YouTube Music for
 * playback) and their releases, each opening as a Spotify album page.
 */
export default function SpotifyArtistPage() {
  const id = decodeURIComponent(useParams().id ?? '');
  const extension = useExtension();
  const signedIn = useSpotifySignedIn();
  const artist = useSpotifyArtist(id);
  const rows = useMatchedSpotifyTracks(signedIn ? artist.data?.topTracks : undefined);
  usePageTint(useArtworkColor(artist.data?.imageUrl));

  if (extension.state === 'missing') return <NeedsExtension what="Spotify artists" />;
  if (!signedIn) return <EmptyState title="Sign in to Spotify" detail="Open Spotify in the sidebar to connect your account." />;
  if (artist.isError && !artist.data) return <LoadError error={artist.error} onRetry={() => void artist.refetch()} />;
  if (!artist.data) return <ArtistSkeleton />;

  const info = artist.data;
  const playable = rows.filter((t) => !t.unavailable);
  const context = {
    source: { title: info.name, type: 'artist' as const, id: `spotify:artist:${id}` },
    fallbackArtwork: info.imageUrl,
  };
  const releases: MusicItem[] = info.releases.map((card) => ({
    kind: 'spotify-album',
    id: card.id,
    title: card.name,
    subtitle: card.subtitle?.trim() || 'Album',
    artists: [],
    album: null,
    thumbnail: card.imageUrl,
    wide: false,
    durationSec: null,
    explicit: false,
  }));
  const shelves: Shelf[] = releases.length
    ? [{ title: 'Popular releases', strapline: 'From Spotify', layout: 'square', items: releases, seeAll: null }]
    : [];

  return (
    <>
      <div className="mx-(--body-gutter) pt-5">
        <BackButton />
      </div>
      <div className="mx-(--body-gutter) mb-8 flex flex-col items-center pt-3 text-center">
        <div className="relative w-[200px] max-md:w-[min(200px,55vw)]">
          <Artwork src={info.imageUrl} displayWidth={640} radius="50%" eager />
        </div>
        <h1 className="mt-6 type-large-title-emphasized leading-[30px]">{info.name}</h1>
        <div className="mt-1 type-callout-emphasized text-secondary">Artist</div>
        <div className="mt-4 flex items-center gap-3.5">
          <button className={detailButton.circle} aria-label="Shuffle" disabled={!playable.length} onClick={() => shuffleList(playable, context)}>
            <Shuffle size={18} strokeWidth={2.2} />
          </button>
          <button className={detailButton.pill} disabled={!playable.length} onClick={() => playList(playable, 0, context)}>
            <PlayIcon size={18} />
            <span>Play</span>
          </button>
        </div>
      </div>
      {rows.length > 0 && (
        <section aria-label="Top songs">
          <h2 className="mx-(--body-gutter) mt-3 mb-2 type-title-2-emphasized">Top songs</h2>
          <TrackList tracks={rows} variant="playlist" fallbackArtwork={info.imageUrl} source={context.source} />
        </section>
      )}
      <Shelves shelves={shelves} />
      <footer className={detailFooter}>
        <p>From Spotify. Songs are matched to YouTube Music by title, artist and length.</p>
      </footer>
    </>
  );
}

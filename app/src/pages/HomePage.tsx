import { useEffect, useRef } from 'react';
import { PageHeader } from '@/components/PageHeader';
import { Shelves, TrackShelf } from '@/components/music/ShelfView';
import { EmptyState, LoadError, LoadMoreError, NeedsExtension } from '@/components/music/States';
import { useHome, useLibrary, useYouTubeReady } from '@/data/music/queries';
import { useSpotifyHomeShelves } from '@/data/spotify/home';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';
import { useYtAuth } from '@/extension/useYtAuth';
import type { Track } from '@/data/music/types';
import { HomeSkeleton } from '@/skeletons/PageSkeletons';
import { ShelfSkeleton } from '@/skeletons/ShelfSkeleton';

const RECENT_TITLE = 'Recently Played';
const RECENT_LIMIT = 20;
const RECENT_SOURCE = { title: RECENT_TITLE, type: 'home' as const };

/**
 * The account's listening history, newest first, one row per song
 * (YtMusicRepository.recentlyPlayed): the first 20, signed in only. The same
 * query as Library's Recently Played, so either page warms the other.
 */
function useRecentlyPlayed(): Track[] {
  const history = useLibrary('recent');
  const first = history.data?.pages[0]?.data.tracks ?? [];
  const seen = new Set<string>();
  return first.filter((t) => !seen.has(t.videoId) && seen.add(t.videoId)).slice(0, RECENT_LIMIT);
}

/** YouTube Music's home feed, as Apple's Home: shelf after shelf, more as you scroll. */
export default function HomePage() {
  const { missing } = useYouTubeReady();
  const ytAuth = useYtAuth();
  const ytSignedIn = ytAuth.state === 'ready' && ytAuth.auth.signedIn;
  const spotifySignedIn = useSpotifySignedIn();
  // Spotify-only Home: the user is signed in to Spotify but not YouTube Music,
  // so Spotify's playlists and tracks fill the page on their own — no anonymous
  // YouTube shelves mixed in. Signed in to both: YouTube's feed stays primary
  // and Spotify's shelves follow it. Layout and playback stay BitChord's own.
  const spotifyOnly = spotifySignedIn && !ytSignedIn;
  const home = useHome(!spotifyOnly);
  const recent = useRecentlyPlayed();
  const spotify = useSpotifyHomeShelves(spotifySignedIn);
  const sentinel = useRef<HTMLDivElement>(null);

  // Loads the next shelves before the bottom comes into view; after a failed
  // page it waits for Try Again rather than retrying on every scroll.
  useEffect(() => {
    const el = sentinel.current;
    if (!el || !home.hasNextPage || home.isFetchNextPageError) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry?.isIntersecting && !home.isFetchingNextPage) void home.fetchNextPage();
      },
      { root: document.getElementById('scrollable-page'), rootMargin: '600px' },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [home.hasNextPage, home.isFetchingNextPage, home.isFetchNextPageError, home.fetchNextPage]);

  if (spotifyOnly) {
    if (spotify.loading && !spotify.shelves.length) return <HomeSkeleton />;
    const title = spotify.greeting ?? 'Home';
    if (spotify.error && !spotify.shelves.length) {
      return (
        <>
          <PageHeader title={title} />
          <LoadError error={spotify.error} onRetry={spotify.retry} />
        </>
      );
    }
    if (!spotify.shelves.length) {
      return (
        <>
          <PageHeader title={title} />
          <EmptyState title="No Spotify recommendations yet" detail="Spotify didn’t send a Home feed for this account. Try again in a moment." />
        </>
      );
    }
    return (
      <>
        <PageHeader title={title} />
        <Shelves shelves={spotify.shelves} />
      </>
    );
  }

  if (missing) {
    return (
      <>
        <PageHeader title="Home" />
        <NeedsExtension />
      </>
    );
  }
  // Only a failed first page replaces the feed; a later one is shown under it.
  if (home.isError && !home.data) {
    return (
      <>
        <PageHeader title="Home" />
        <LoadError error={home.error} onRetry={() => void home.refetch()} />
      </>
    );
  }
  if (!home.data) return <HomeSkeleton />;

  // YouTube's feed can carry its own, older Recently Played; the history wins, as on the phone.
  const shelves = home.data.pages
    .flatMap((page) => page.data)
    .filter((shelf) => !(recent.length > 0 && shelf.title.trim().toLowerCase() === RECENT_TITLE.toLowerCase()));
  const tailShelves = ytSignedIn && spotifySignedIn ? spotify.shelves : [];
  return (
    <>
      <PageHeader title="Home" />
      {recent.length > 0 && <TrackShelf title={RECENT_TITLE} to="/library/recent" tracks={recent} source={RECENT_SOURCE} />}
      <Shelves shelves={shelves} />
      {tailShelves.length > 0 && <Shelves shelves={tailShelves} />}
      <div ref={sentinel} />
      {home.isFetchingNextPage && <ShelfSkeleton kind="square" />}
      {home.isFetchNextPageError && <LoadMoreError onRetry={() => void home.fetchNextPage()} />}
    </>
  );
}

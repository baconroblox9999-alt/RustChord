import { useQuery } from '@tanstack/react-query';
import type { SpotifyBrowseCategory, SpotifyCard } from '@bitchord/shared/bridge';
import { useEffect, useState } from 'react';
import { useSearchParams } from 'react-router';
import { searchAddons } from '@/addons/resolve';
import { addonName, ensureAddonsLoaded, useAddons } from '@/addons/store';
import { TrackList } from '@/components/music/TrackList';
import { config } from '@/config';
import type { Track } from '@/data/music/types';
import { PrefetchLink } from '@/components/PrefetchLink';
import { Artwork } from '@/components/music/Artwork';
import { CategoryTiles } from '@/components/music/CategoryTiles';
import { hrefFor } from '@/components/music/links';
import { playSpotifyTrack, playTrack, toTrack } from '@/components/music/play';
import { SearchField } from '@/components/music/SearchField';
import { Shelves } from '@/components/music/ShelfView';
import { TrackMenu } from '@/components/music/TrackMenu';
import { EmptyState, LoadError, NeedsExtension } from '@/components/music/States';
import { useCategories, useSearch, useYouTubeReady } from '@/data/music/queries';
import { fetchSpotifyBrowseAll, fetchSpotifySearch } from '@/data/spotify/api';
import { spotifyCardItem } from '@/data/spotify/home';
import { useMatchedSpotifyTracks } from '@/data/spotify/search';
import { useSpotifySignedIn } from '@/extension/useSpotifyAuth';
import { useYtAuth } from '@/extension/useYtAuth';
import type { MusicItem, SearchResults, Shelf } from '@/data/music/types';
import { isMusicItemCurrent, isTrackRowCurrent } from '@/components/music/nowPlayingMatch';
import { PlayingIndicator } from '@/components/music/PlayingIndicator';
import { SkeletonBlock, SkeletonLine } from '@/components/Skeleton';
import { ShelfSkeleton } from '@/skeletons/ShelfSkeleton';
import { usePlayer } from '@/state/player';

const KIND_LABEL: Record<MusicItem['kind'], string> = {
  song: 'Song',
  video: 'Video',
  album: 'Album',
  playlist: 'Playlist',
  'spotify-playlist': 'Spotify Playlist',
  'spotify-album': 'Album',
  'spotify-artist': 'Artist',
  'spotify-category': 'Spotify',
  artist: 'Artist',
  episode: 'Episode',
  podcast: 'Podcast',
  unknown: '',
};

/** Apple's result shelves, in its order, from results grouped by kind. */
function shelvesFor(results: SearchResults): Shelf[] {
  const shelf = (title: string, items: MusicItem[], layout: Shelf['layout']): Shelf | null =>
    items.length ? { title, strapline: null, layout, items, seeAll: null } : null;
  return [
    shelf('Artists', results.artists, 'circle'),
    shelf('Albums', results.albums, 'square'),
    shelf('Songs', results.songs, 'tracks'),
    shelf('Playlists', results.playlists, 'square'),
    shelf('Videos', results.videos, 'video'),
  ].filter((s): s is Shelf => !!s);
}

const sectionTitle = 'mx-(--body-gutter) mt-3 type-title-2-emphasized';
const subSectionTitle = 'mx-(--body-gutter) mt-5 mb-1 type-title-3-emphasized';
// Top Results: 3 columns, gap 20px; 118px cards with 90px artwork.
const topGrid =
  'mx-(--body-gutter) mt-3 mb-8 grid grid-cols-3 gap-5 max-lg:grid-cols-2 max-[607px]:grid-cols-[minmax(0,1fr)] max-[607px]:gap-1';
// The card is a relative box and the play/link layer fills it: a playable
// item's track menu is a sibling over the card's bottom-right corner, because a
// button can't be nested inside the card's own link or button.
const topCard = 'group/top relative rounded-[8px] bg-quinary hover:bg-quaternary';
const top =
  'grid min-h-[118px] w-full grid-cols-[90px_minmax(0,1fr)] items-center gap-x-3.5 px-3 py-3.5 text-left';
const topMenu =
  'absolute right-2 bottom-2 z-3 grid size-7 place-items-center rounded-full text-key opacity-0 transition-opacity duration-100 ease-in group-hover/top:opacity-100 focus-visible:opacity-100 hover:bg-quinary data-open:opacity-100';
const topText = 'flex min-w-0 flex-col gap-0.5';

function TopResult({ item }: { item: MusicItem }) {
  const href = hrefFor(item);
  const playable = item.kind === 'song' || item.kind === 'video';
  const current = usePlayer((s) => {
    const activeSource = s.nowPlaying ? (s.queue[s.index]?.source ?? null) : null;
    if (isMusicItemCurrent(s.nowPlaying?.videoId, activeSource, item, s.nowPlaying?.aliasVideoIds)) return true;
    return playable
      ? isTrackRowCurrent(s.nowPlaying, activeSource, {
          videoId: item.id,
          title: item.title,
          artists: item.artists,
          durationSec: item.durationSec,
        })
      : false;
  });
  const playing = usePlayer((s) => current && (s.status === 'playing' || s.status === 'buffering'));
  const body = (
    <>
      <div className="relative w-[90px]">
        <Artwork
          src={item.thumbnail}
          displayWidth={90}
          aspect={item.wide ? 16 / 9 : 1}
          radius={item.kind === 'artist' ? '50%' : 'var(--radius-artwork-small)'}
        />
        {current && (
          <PlayingIndicator
            playing={playing}
            className="pointer-events-none absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2"
          />
        )}
      </div>
      <div className={playable ? `${topText} pr-9` : topText}>
        <span className="line-clamp-2 type-title-3">{item.title}</span>
        <span className="truncate type-callout text-secondary">
          {[KIND_LABEL[item.kind], item.kind === 'artist' ? null : item.artists.map((a) => a.name).join(', ')].filter(Boolean).join(' · ')}
        </span>
      </div>
    </>
  );
  return (
    <div className={topCard}>
      {href ? (
        <PrefetchLink to={href} className={top}>
          {body}
        </PrefetchLink>
      ) : (
        <button className={top} onClick={() => playTrack(item)}>
          {body}
        </button>
      )}
      {playable && <TrackMenu track={toTrack(item)} className={topMenu} />}
    </div>
  );
}

function ResultsSkeleton() {
  return (
    <div aria-busy="true">
      <div className={sectionTitle}>
        <SkeletonLine lineHeight={22} fontSize={17} width={130} />
      </div>
      <div className={topGrid} aria-hidden="true">
        {Array.from({ length: 6 }, (_, i) => (
          <div key={i} className={`${topCard} ${top}`}>
            <SkeletonBlock width={90} height={90} radius="var(--radius-artwork-small)" />
            <div className={topText}>
              <SkeletonLine lineHeight={20} fontSize={15} width="70%" />
              <SkeletonLine lineHeight={15} fontSize={12} width="40%" />
            </div>
          </div>
        ))}
      </div>
      <ShelfSkeleton kind="circle" />
      <ShelfSkeleton kind="square" />
    </div>
  );
}

// ---- Spotify results -------------------------------------------------------

const SPOTIFY_CARD_LABEL: Record<SpotifyCard['kind'], string> = {
  track: 'Song',
  artist: 'Artist',
  album: 'Album',
  playlist: 'Playlist',
};

function spotifyCardMeta(card: SpotifyCard): string {
  if (card.kind === 'artist') return 'Artist';
  const sub = card.kind === 'track' ? (card.track?.artist ?? '') : (card.subtitle ?? '');
  return [SPOTIFY_CARD_LABEL[card.kind], sub.trim()].filter(Boolean).join(' · ');
}

function spotifyCardHref(card: SpotifyCard): string | null {
  switch (card.kind) {
    case 'artist':
      return `/spotify/artist/${encodeURIComponent(card.id)}`;
    case 'album':
      return `/spotify/album/${encodeURIComponent(card.id)}`;
    case 'playlist':
      return `/spotify/playlist/${encodeURIComponent(card.id)}`;
    default:
      return null;
  }
}

/** A Spotify card as a MusicItem (playlists, albums, artists), or null for a song. */
function spotifyCardShelf(title: string, cards: SpotifyCard[], layout: Shelf['layout']): Shelf | null {
  const items = cards.map(spotifyCardItem).filter((item): item is MusicItem => !!item);
  return items.length ? { title, strapline: 'From Spotify', layout, items, seeAll: null } : null;
}

/** Spotify's "Top result": a link for an artist, album or playlist; plays a song through its YouTube Music match. */
function SpotifyTopResult({ card, query }: { card: SpotifyCard; query: string }) {
  const [busy, setBusy] = useState(false);
  const [missing, setMissing] = useState(false);
  const href = spotifyCardHref(card);
  const body = (
    <>
      <div className="relative w-[90px]">
        <Artwork
          src={card.imageUrl}
          displayWidth={90}
          aspect={1}
          radius={card.kind === 'artist' ? '50%' : 'var(--radius-artwork-small)'}
        />
      </div>
      <div className={topText}>
        <span className="line-clamp-2 type-title-3">{card.name}</span>
        <span className="truncate type-callout text-secondary">{missing ? 'Not on YouTube Music' : spotifyCardMeta(card)}</span>
      </div>
    </>
  );
  return (
    <div className={`${topCard} max-w-[440px]`}>
      {href ? (
        <PrefetchLink to={href} className={top}>
          {body}
        </PrefetchLink>
      ) : (
        <button
          className={`${top} disabled:opacity-70`}
          disabled={busy || !card.track}
          title={missing ? 'Not found on YouTube Music' : `Play ${card.name}`}
          onClick={async () => {
            if (!card.track) return;
            setBusy(true);
            setMissing(false);
            const played = await playSpotifyTrack(card.track, { title: `Spotify: ${query}`, type: 'search' });
            if (!played) setMissing(true);
            setBusy(false);
          }}
        >
          {body}
        </button>
      )}
    </div>
  );
}

/**
 * Spotify results in Spotify's own order: Top result, Songs (Spotify's songs,
 * each matched to its YouTube Music song before playing), Artists, Albums and
 * Playlists. Led by this when only Spotify is signed in; shown below YouTube's
 * results when both accounts are connected.
 */
function SpotifyResults({ query }: { query: string }) {
  const signedIn = useSpotifySignedIn();
  const search = useQuery({
    queryKey: ['spotify', 'search', query],
    queryFn: () => fetchSpotifySearch(query),
    enabled: signedIn && query.trim().length > 0,
    staleTime: 5 * 60_000,
  });
  const rows = useMatchedSpotifyTracks(search.data?.tracks);
  if (!signedIn) return null;

  if (search.isPending) {
    return (
      <section aria-label="Spotify results">
        <h2 className={sectionTitle}>Spotify</h2>
        <ShelfSkeleton kind="tracks" />
      </section>
    );
  }
  if (!search.data) {
    return (
      <section aria-label="Spotify results">
        <h2 className={sectionTitle}>Spotify</h2>
        <LoadError error={search.error} onRetry={() => void search.refetch()} />
      </section>
    );
  }
  const data = search.data;
  const shelves = [
    spotifyCardShelf('Artists', data.artists, 'circle'),
    spotifyCardShelf('Albums', data.albums, 'square'),
    spotifyCardShelf('Playlists', data.playlists, 'square'),
  ].filter((shelf): shelf is Shelf => !!shelf);
  if (!data.top && !rows.length && !shelves.length) {
    return <EmptyState title="No Results" detail={`Spotify has nothing for “${query}”.`} />;
  }
  return (
    <section aria-label="Spotify results">
      <h2 className={sectionTitle}>Spotify</h2>
      {data.top && (
        <>
          <h3 className={subSectionTitle}>Top result</h3>
          <div className="mx-(--body-gutter) mt-3 mb-8">
            <SpotifyTopResult card={data.top} query={query} />
          </div>
        </>
      )}
      {rows.length > 0 && (
        <>
          <h3 className={subSectionTitle}>Songs</h3>
          <TrackList
            tracks={rows}
            variant="playlist"
            source={{ title: `Spotify: ${query}`, type: 'search' }}
          />
        </>
      )}
      <Shelves shelves={shelves} />
    </section>
  );
}

function spotifyColor(color: string | null): string {
  return color && /^#[0-9a-f]{3,8}$/i.test(color) ? color : '#3c3c3c';
}

/** A "Browse all" category tile, as Spotify's search landing draws it. */
function SpotifyCategoryTile({ category }: { category: SpotifyBrowseCategory }) {
  return (
    <PrefetchLink
      to={`/search?q=${encodeURIComponent(category.name)}`}
      className="group/tile relative aspect-[1.85/1] overflow-hidden rounded-[10px] p-3 transition-[filter] duration-100 hover:brightness-[1.12]"
      style={{ backgroundColor: spotifyColor(category.color) }}
    >
      <span className="relative z-1 block max-w-[72%] pe-1 type-title-3-emphasized text-white drop-shadow-[0_1px_2px_rgb(0_0_0/0.45)]">
        {category.name}
      </span>
      {category.imageUrl && (
        <img
          src={category.imageUrl}
          alt=""
          aria-hidden="true"
          loading="lazy"
          decoding="async"
          draggable={false}
          referrerPolicy="no-referrer"
          className="absolute -right-3 -bottom-2 aspect-square w-[52%] rotate-[25deg] rounded-[4px] object-cover shadow-[0_6px_14px_rgb(0_0_0/0.45)] transition-transform duration-150 group-hover/tile:scale-105"
        />
      )}
    </PrefetchLink>
  );
}

/** No query yet, Spotify-only account: Spotify's real "Browse all" grid, as on its search tab. */
function SpotifyLanding() {
  const signedIn = useSpotifySignedIn();
  const browse = useQuery({
    queryKey: ['spotify', 'data', 'browse-all'],
    queryFn: fetchSpotifyBrowseAll,
    enabled: signedIn,
    staleTime: 30 * 60_000,
  });
  if (browse.isError && !browse.data) return <LoadError error={browse.error} onRetry={() => void browse.refetch()} />;
  if (!browse.data) {
    return (
      <div>
        <div className={sectionTitle}>
          <SkeletonLine lineHeight={22} fontSize={17} width={130} />
        </div>
        <div className="mx-(--body-gutter) mt-3 mb-8 grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6" aria-hidden="true">
          {Array.from({ length: 12 }, (_, i) => (
            <SkeletonBlock key={i} aspectRatio="1.85 / 1" radius="10px" />
          ))}
        </div>
      </div>
    );
  }
  if (!browse.data.length) {
    return <EmptyState title="Nothing to browse" detail="Spotify didn’t send any categories. Try again in a moment." />;
  }
  return (
    <section aria-label="Browse all">
      <h2 className={sectionTitle}>Browse all</h2>
      <div className="mx-(--body-gutter) mt-3 mb-8 grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6">
        {browse.data.map((category) => (
          <SpotifyCategoryTile key={`${category.id}-${category.name}`} category={category} />
        ))}
      </div>
    </section>
  );
}

function Results({ query }: { query: string }) {
  const search = useSearch(query);
  const spotifySignedIn = useSpotifySignedIn();
  if (search.isError) return <LoadError error={search.error} onRetry={() => void search.refetch()} />;
  if (!search.data) return <ResultsSkeleton />;
  const results = search.data;
  const shelves = shelvesFor(results);
  if (!results.top.length && !shelves.length) {
    if (spotifySignedIn) return <SpotifyResults query={query} />;
    return <EmptyState title="No Results" detail={`Try a new search for something other than “${query}”.`} />;
  }
  return (
    <>
      {results.top.length > 0 && (
        <section aria-label="Top Results">
          <h2 className={sectionTitle}>Top Results</h2>
          <div className={topGrid}>
            {results.top.map((item) => (
              <TopResult key={item.id} item={item} />
            ))}
          </div>
        </section>
      )}
      <Shelves shelves={shelves} />
      {spotifySignedIn && <SpotifyResults query={query} />}
    </>
  );
}

function Landing() {
  const categories = useCategories();
  if (categories.isError) return <LoadError error={categories.error} onRetry={() => void categories.refetch()} />;
  if (!categories.data) {
    return (
      <div className="mx-(--body-gutter) mt-[46px] mb-8 grid grid-cols-4 gap-5" aria-busy="true">
        {Array.from({ length: 12 }, (_, i) => (
          <SkeletonBlock key={i} aspectRatio="16 / 9" radius="var(--radius-artwork-large)" />
        ))}
      </div>
    );
  }
  return <CategoryTiles groups={categories.data.map((g) => ({ ...g, title: g.title || 'Browse Categories' }))} />;
}

/**
 * The enabled addons' rows for [query], played as they are (the phone's Addons
 * search). Each addon's rows in its own order, addons in theirs.
 */
function AddonResults({ query }: { query: string }) {
  const results = useQuery({
    queryKey: ['addons', 'search', query],
    queryFn: () => searchAddons(query),
    staleTime: 5 * 60_000,
  });
  if (results.isError) return <LoadError error={results.error} onRetry={() => void results.refetch()} />;
  if (!results.data) return <ResultsSkeleton />;
  if (!results.data.length) {
    return <EmptyState title="No Results" detail={`None of your addons has anything for “${query}”.`} />;
  }
  const tracks: Track[] = results.data.map(({ key, row, source }) => ({
    videoId: key,
    title: row.title,
    artists: row.artist ? [{ name: row.artist, id: null }] : [{ name: addonName(source), id: null }],
    album: row.album ? { name: row.album, id: null } : null,
    durationSec: row.durationSec,
    explicit: false,
    thumbnail: row.artwork,
    index: null,
    plays: [addonName(source), row.isHiRes ? 'Hi-Res' : row.audioQuality].filter(Boolean).join(' · ') || null,
  }));
  return (
    <section aria-label="Addon results" className="mt-3">
      <TrackList tracks={tracks} variant="playlist" source={{ title: `Addons: ${query}`, type: 'search' }} />
    </section>
  );
}

const scopeButton =
  'rounded-[7px] px-3 py-[3px] type-callout-emphasized text-secondary aria-pressed:bg-segmented-selected aria-pressed:text-primary aria-pressed:shadow-[0_1px_3px_rgb(0_0_0/0.12)]';

/** YouTube Music or your addons, under the field (the phone's search source chips). Desktop, with an addon on. */
function ScopePicker({
  scope,
  onChange,
  spotifyOnly = false,
}: {
  scope: 'music' | 'addons';
  onChange: (scope: 'music' | 'addons') => void;
  spotifyOnly?: boolean;
}) {
  const anyAddon = useAddons((s) => s.sources.some((x) => x.enabled));
  useEffect(() => void ensureAddonsLoaded(), []);
  if (!config.desktop || !anyAddon) return null;
  return (
    <div className="mx-(--body-gutter) mt-1 flex">
      <div className="inline-flex gap-0.5 rounded-[9px] bg-segmented p-0.5" role="group" aria-label="Search in">
        <button className={scopeButton} aria-pressed={scope === 'music'} onClick={() => onChange('music')}>
          {spotifyOnly ? 'Spotify' : 'YouTube Music'}
        </button>
        <button className={scopeButton} aria-pressed={scope === 'addons'} onClick={() => onChange('addons')}>
          Addons
        </button>
      </div>
    </div>
  );
}

/** Search (report §6): a sticky bar with the field, then categories or grouped results. */
export default function SearchPage() {
  const { missing } = useYouTubeReady();
  const [params, setParams] = useSearchParams();
  const query = params.get('q') ?? '';
  const scope = config.desktop && params.get('in') === 'addons' ? 'addons' : 'music';
  const ytAuth = useYtAuth();
  const ytSignedIn = ytAuth.state === 'ready' && ytAuth.auth.signedIn;
  const spotifySignedIn = useSpotifySignedIn();
  const spotifyOnly = spotifySignedIn && !ytSignedIn;
  const setSearch = (q: string, nextScope = scope) =>
    setParams({ ...(q ? { q } : {}), ...(nextScope === 'addons' ? { in: 'addons' } : {}) });

  return (
    <>
      {/*
        The sticky scope bar holding the field (report §6: 62px, padding 12px 0). Its glass sits on
        a layer behind it, not on the bar: an element with a backdrop-filter is a backdrop root, so
        the suggestions inside it could only blur the bar itself and showed the page underneath unblurred.
      */}
      <div className="sticky top-0 z-[calc(var(--z-default)+5)] flex justify-center px-(--body-gutter) py-3 before:absolute before:inset-0 before:-z-1 before:bg-header-material before:[backdrop-filter:saturate(180%)_blur(20px)]">
        <SearchField
          initial={query}
          onSearch={(q) => setSearch(q)}
          source={spotifyOnly ? 'spotify' : 'youtube'}
          placeholder={spotifyOnly ? 'Search Spotify' : undefined}
        />
      </div>
      <ScopePicker scope={scope} onChange={(next) => setSearch(query, next)} spotifyOnly={spotifyOnly} />
      {scope === 'addons' ? (
        query ? (
          <AddonResults query={query} />
        ) : (
          <EmptyState title="Search Your Addons" detail="Songs straight from your addons, in the quality they offer." />
        )
      ) : missing && !spotifyOnly ? (
        <NeedsExtension what="and search YouTube Music" />
      ) : query ? (
        spotifyOnly ? (
          <SpotifyResults query={query} />
        ) : (
          <Results query={query} />
        )
      ) : spotifyOnly ? (
        <SpotifyLanding />
      ) : (
        <Landing />
      )}
    </>
  );
}

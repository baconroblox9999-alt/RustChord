import { useQuery } from '@tanstack/react-query';
import type { SpotifyCard } from '@bitchord/shared/bridge';
import { Search, X } from 'lucide-react';
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { useNavigate } from 'react-router';
import { useSuggestions } from '@/data/music/queries';
import type { MusicItem } from '@/data/music/types';
import { fetchSpotifySearch } from '@/data/spotify/api';
import { Artwork } from './Artwork';
import { hrefFor } from './links';
import { playTrack, toTrack } from './play';
import { TrackMenu } from './TrackMenu';

type Option =
  | { kind: 'query'; text: string; typed: string; rest: string }
  | { kind: 'item'; item: MusicItem }
  | { kind: 'spotify'; card: SpotifyCard };

/** The typeahead row's second line: what kind of card Spotify returned, and its artist/owner. */
function spotifyCardLine(card: SpotifyCard): string {
  const label = { track: 'Song', artist: 'Artist', album: 'Album', playlist: 'Playlist' }[card.kind];
  if (card.kind === 'artist') return label;
  const detail = card.kind === 'track' ? (card.track?.artist ?? '') : (card.subtitle ?? '');
  return [label, detail.trim()].filter(Boolean).join(' • ');
}

/** Where picking a Spotify typeahead card goes: artist/album/playlist pages, or null for songs. */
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

/** Spotify's typeahead options: top result first, then songs, artists, albums and playlists. */
function spotifyOptions(cards: { top: SpotifyCard | null; tracks: SpotifyCard[]; artists: SpotifyCard[]; albums: SpotifyCard[]; playlists: SpotifyCard[] }): SpotifyCard[] {
  const out: SpotifyCard[] = [];
  const seen = new Set<string>();
  const push = (card: SpotifyCard) => {
    const key = `${card.kind}:${card.id}`;
    if (seen.has(key) || out.length >= 10) return;
    seen.add(key);
    out.push(card);
  };
  if (cards.top) push(cards.top);
  for (const card of cards.tracks.slice(0, 5)) push(card);
  for (const card of cards.artists.slice(0, 3)) push(card);
  for (const card of cards.albums.slice(0, 2)) push(card);
  for (const card of cards.playlists.slice(0, 2)) push(card);
  return out;
}

/**
 * The centred search field and its suggestions (report §6): a pill field, and
 * a glass dropdown of completions, then artist, album and song suggestions.
 * Arrow keys move through it; Enter picks; Escape closes.
 *
 * With `source="spotify"` the typeahead is Spotify's own: its top result and
 * matched songs, artists, albums and playlists, already signed in through the
 * bridge, never YouTube Music's anonymous suggestions.
 */
export function SearchField({
  initial,
  onSearch,
  source = 'youtube',
  placeholder = 'Artists, Songs, Lyrics, and More',
}: {
  initial: string;
  onSearch: (query: string) => void;
  /** Which catalogue's typeahead leads the dropdown. */
  source?: 'youtube' | 'spotify';
  placeholder?: string;
}) {
  const [value, setValue] = useState(initial);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const input = useRef<HTMLInputElement>(null);
  const listId = useId();
  const navigate = useNavigate();
  const spotifyMode = source === 'spotify';
  const suggestions = useSuggestions(!spotifyMode && open ? value : '');

  const [debouncedSpotify, setDebouncedSpotify] = useState('');
  useEffect(() => {
    if (!spotifyMode) return;
    const timer = setTimeout(() => setDebouncedSpotify(value.trim()), 220);
    return () => clearTimeout(timer);
  }, [value, spotifyMode]);
  const spotifySuggestions = useQuery({
    queryKey: ['spotify', 'search', debouncedSpotify],
    queryFn: () => fetchSpotifySearch(debouncedSpotify),
    enabled: spotifyMode && open && debouncedSpotify.length > 0,
    staleTime: 60_000,
  });

  // A suggestion's track menu takes focus when it opens (Menu focuses its
  // first item), which would otherwise read as the field blurring and close
  // the dropdown under the open menu. While a menu is open the blur close is
  // held off; when the menu closes, its pick is done, so the dropdown
  // closes with it.
  const menuOpen = useRef(false);
  const onMenuOpenChange = useCallback((isOpen: boolean) => {
    const wasOpen = menuOpen.current;
    menuOpen.current = isOpen;
    if (!isOpen && wasOpen) setOpen(false);
  }, []);

  useEffect(() => setValue(initial), [initial]);

  const spotifyData = spotifyMode && debouncedSpotify === value.trim() ? spotifySuggestions.data : undefined;
  const spotifyCards: SpotifyCard[] = spotifyData
    ? spotifyOptions({
        top: spotifyData.top,
        tracks: spotifyData.tracks.map((track) => ({
          kind: 'track' as const,
          id: track.id,
          uri: `spotify:track:${track.id}`,
          name: track.title,
          subtitle: track.artist,
          imageUrl: track.imageUrl,
          track,
        })),
        artists: spotifyData.artists,
        albums: spotifyData.albums,
        playlists: spotifyData.playlists,
      })
    : [];
  const options: Option[] = spotifyMode
    ? spotifyCards.map((card) => ({ kind: 'spotify' as const, card }))
    : [
        ...(suggestions.data?.queries ?? []).map((q) => ({ kind: 'query' as const, ...q })),
        ...(suggestions.data?.items ?? []).map((item) => ({ kind: 'item' as const, item })),
      ];
  const showList = open && value.trim().length > 0 && options.length > 0;

  const pick = (option: Option | undefined) => {
    if (menuOpen.current) return;
    setOpen(false);
    setActive(-1);
    if (!option) return onSearch(value.trim());
    if (option.kind === 'query') {
      setValue(option.text);
      return onSearch(option.text);
    }
    if (option.kind === 'spotify') {
      const href = spotifyCardHref(option.card);
      if (href) return navigate(href);
      const text = [option.card.name, option.card.track?.artist].filter((s) => s && s.trim()).join(' ');
      setValue(text);
      return onSearch(text);
    }
    const href = hrefFor(option.item);
    if (href) navigate(href);
    else playTrack(option.item);
  };

  return (
    <div className="relative w-[min(492px,100%)]">
      <form
        className="relative flex items-center"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          pick(active >= 0 ? options[active] : undefined);
        }}
      >
        <Search size={15} strokeWidth={2.4} className="pointer-events-none absolute left-2.5 text-secondary" aria-hidden="true" />
        <input
          ref={input}
          className="h-[38px] w-full rounded-pill border border-search-border bg-page pt-1.5 pr-[30px] pb-[5px] pl-7 type-body text-primary placeholder:text-tertiary [&::-webkit-search-cancel-button]:hidden"
          type="search"
          value={value}
          placeholder={placeholder}
          aria-label="Search"
          role="combobox"
          aria-expanded={showList}
          aria-controls={listId}
          aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => {
            setValue(e.target.value);
            setOpen(true);
            setActive(-1);
          }}
          onFocus={() => setOpen(true)}
          onBlur={() => setTimeout(() => { if (!menuOpen.current) setOpen(false); }, 120)}
          onKeyDown={(e) => {
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              setActive((i) => Math.min(i + 1, options.length - 1));
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              setActive((i) => Math.max(i - 1, -1));
            } else if (e.key === 'Escape') {
              setOpen(false);
            }
          }}
        />
        {value && (
          <button
            type="button"
            className="absolute right-[9px] grid size-4 place-items-center rounded-full bg-tertiary text-page"
            aria-label="Clear"
            onClick={() => {
              setValue('');
              input.current?.focus();
            }}
          >
            <X size={12} strokeWidth={3} />
          </button>
        )}
      </form>
      {showList && (
        // The dropdown: 302px of glass, 3px under the field.
        <ul
          id={listId}
          className="absolute top-[calc(100%+3px)] left-0 z-(--z-contextual-menus) max-h-[min(700px,70vh)] w-[302px] overflow-y-auto rounded-[9px] border border-[#00000033] bg-thick-material py-1.5 shadow-[inset_0_0_0_1px_#ffffff33,0_8px_40px_#0000008c] [backdrop-filter:blur(60px)_saturate(2.2)]"
          role="listbox"
        >
          {options.map((option, i) => {
            if (option.kind === 'spotify') {
              const card = option.card;
              return (
                <li
                  key={`sp-${card.kind}-${card.id}`}
                  id={`${listId}-${i}`}
                  role="option"
                  aria-selected={i === active}
                  className={`${lockup} ${lockupCols}`}
                  data-active={i === active || undefined}
                  onMouseDown={(e) => e.preventDefault()}
                  onMouseEnter={() => setActive(i)}
                  onClick={() => pick(option)}
                >
                  <div className="w-[46px]">
                    <Artwork
                      src={card.imageUrl}
                      displayWidth={46}
                      radius={card.kind === 'artist' ? '50%' : 'var(--radius-artwork-small)'}
                    />
                  </div>
                  <div className="flex min-w-0 flex-col">
                    <span className="truncate type-body">{card.name}</span>
                    <span className="mt-px truncate type-callout text-secondary group-data-active/option:text-white">
                      {spotifyCardLine(card)}
                    </span>
                  </div>
                </li>
              );
            }
            const item = option.kind === 'item' ? option.item : null;
            const playable = item !== null && (item.kind === 'song' || item.kind === 'video');
            return (
            <li
              key={option.kind === 'query' ? `q-${option.text}` : `i-${option.item.id}`}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === active}
              className={option.kind === 'query' ? hint : `${lockup} ${playable ? lockupMenuCols : lockupCols}`}
              data-active={i === active || undefined}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => setActive(i)}
              onClick={() => pick(option)}
            >
              {option.kind === 'query' ? (
                <>
                  <Search size={13} strokeWidth={2.4} aria-hidden="true" />
                  <span className="truncate">
                    <span className="text-primary group-data-active/option:text-white">{option.typed}</span>
                    <span>{option.rest}</span>
                  </span>
                </>
              ) : (
                <>
                  <div className="w-[46px]">
                    <Artwork
                      src={option.item.thumbnail}
                      displayWidth={46}
                      aspect={option.item.wide ? 16 / 9 : 1}
                      radius={option.item.kind === 'artist' ? '50%' : 'var(--radius-artwork-small)'}
                    />
                  </div>
                  <div className="flex min-w-0 flex-col">
                    <span className="truncate type-body">{option.item.title}</span>
                    <span className="mt-px truncate type-callout text-secondary group-data-active/option:text-white">{option.item.subtitle || kindLabel(option.item.kind)}</span>
                  </div>
                  {playable && item && (
                    <TrackMenu
                      track={toTrack(item)}
                      onOpenChange={onMenuOpenChange}
                      className="grid size-7 place-items-center rounded-full text-secondary opacity-0 transition-opacity duration-100 ease-in group-hover/option:opacity-100 group-data-active/option:text-white focus-visible:opacity-100 hover:bg-quinary group-data-active/option:hover:bg-white/20 data-open:opacity-100"
                    />
                  )}
                </>
              )}
            </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

// A suggestion row; hover or keyboard selection paints it in the key colour, white text.
const optionRow = 'group/option mx-1.5 cursor-default rounded-[3px] data-active:bg-key-bg data-active:text-white';
const hint = `${optionRow} grid grid-cols-[16px_minmax(0,1fr)] items-center p-1 type-body text-secondary`;
const lockup = `${optionRow} mt-1.5 grid items-center gap-x-2.5 p-1.5`;
const lockupCols = 'grid-cols-[46px_minmax(0,1fr)]';
const lockupMenuCols = 'grid-cols-[46px_minmax(0,1fr)_auto]';

function kindLabel(kind: MusicItem['kind']): string {
  return {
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
  }[kind];
}

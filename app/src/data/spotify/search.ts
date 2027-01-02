import { useEffect, useState } from 'react';
import type { SpotifyTrack } from '@bitchord/shared/bridge';
import type { Track } from '@/data/music/types';
import { matchToYouTube, pendingTrack } from './api';

const MATCH_PARALLELISM = 4;

/**
 * Spotify search rows shown at once, each swapped for its matched YouTube
 * Music song as the lookup finishes. Rows still matching are marked
 * `unavailable` and stay unplayable until their match arrives.
 */
export function useMatchedSpotifyTracks(source: SpotifyTrack[] | undefined): Track[] {
  const [rows, setRows] = useState<Track[]>([]);
  useEffect(() => {
    if (!source?.length) {
      setRows([]);
      return;
    }
    let cancelled = false;
    const next = source.map((t) => pendingTrack(t));
    setRows([...next]);
    let cursor = 0;
    const worker = async () => {
      while (!cancelled) {
        const index = cursor++;
        if (index >= source.length) return;
        const track = source[index]!;
        const found = await matchToYouTube(track).catch(() => null);
        if (cancelled) return;
        next[index] = found ?? pendingTrack(track, 'missing');
        setRows([...next]);
      }
    };
    for (let i = 0; i < Math.min(MATCH_PARALLELISM, source.length); i++) void worker();
    return () => {
      cancelled = true;
    };
  }, [source]);
  return rows;
}

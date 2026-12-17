// Finding phones running BitChord on this computer's networks, through the
// Rust backend's mDNS browse (src/connect.rs): one-shot queries from an
// ephemeral port, answered by unicast, plus the default-gateway guesses for
// hotspot/tether links. Nothing here trusts what it finds: a candidate is
// only an address to dial, and who answers is settled by the handshake.

export interface Found {
  /** The phone's Connect id (its TXT `id`); null from a gateway guess until it says hello. */
  id: string | null;
  name: string | null;
  host: string;
  port: number;
  via: 'mdns' | 'gateway' | 'remembered';
}

interface TauriCore {
  invoke: (cmd: string, args?: Record<string, unknown>) => Promise<never>;
}

function tauriCore(): TauriCore | null {
  if (typeof window === 'undefined') return null;
  const t = (window as unknown as { __TAURI__?: { core?: TauriCore } }).__TAURI__;
  return t?.core && typeof t.core.invoke === 'function' ? t.core : null;
}

/** Asks every interface at once; what answers within [waitMs]. */
export async function browse(waitMs = 1500): Promise<Found[]> {
  const core = tauriCore();
  if (!core) return [];
  try {
    return (await core.invoke('connect_browse', { waitMs })) as unknown as Found[];
  } catch {
    return [];
  }
}

/** The default gateways (a phone hotspot or tether), plus each subnet's `.1`. */
export async function gateways(): Promise<string[]> {
  const core = tauriCore();
  if (!core) return [];
  try {
    return (await core.invoke('connect_gateways')) as unknown as string[];
  } catch {
    return [];
  }
}

/** A short fingerprint of the networks this computer is on, to notice when it moves. */
export async function networkSignature(): Promise<string> {
  const core = tauriCore();
  if (!core) return '';
  try {
    const ifs = (await core.invoke('connect_interfaces')) as unknown as string[];
    return [...ifs].sort().join(',');
  } catch {
    return '';
  }
}

export async function localHostname(): Promise<string> {
  const core = tauriCore();
  if (!core) return 'Desktop';
  try {
    return (await core.invoke('connect_hostname')) as unknown as string;
  } catch {
    return 'Desktop';
  }
}

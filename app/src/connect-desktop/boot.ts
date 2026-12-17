// Wires the Connect manager into window.bitchordDesktop.connect, the
// surface desktop/src/preload.ts exposes under Electron (see connect/ipc.ts).

import type { ConnectEvent } from '@bitchord/shared/connect';
import { ConnectManager } from './manager';

export function installDesktopConnect(): void {
  if (typeof window === 'undefined') return;
  const desktop = (window as unknown as { bitchordDesktop?: Record<string, unknown> }).bitchordDesktop;
  if (!desktop || desktop.connect) return;
  const tauri = (window as unknown as { __TAURI__?: unknown }).__TAURI__;
  if (!tauri) return;

  const listeners = new Set<(event: ConnectEvent) => void>();
  const manager = new ConnectManager((event) => {
    for (const cb of [...listeners]) {
      try {
        cb(event);
      } catch {
        /* a listener must not break the manager */
      }
    }
  });

  desktop.connect = {
    snapshot: async () => manager.snapshot(),
    set: async (change: { enabled?: boolean; name?: string | null; form?: 'laptop' | 'desktop' }) => {
      manager.set(change);
      return manager.snapshot();
    },
    pair: async (id: string) => {
      void manager.pair(id);
    },
    cancelPairing: async () => manager.cancelPairing(),
    forget: async (id: string) => manager.forget(id),
    rescan: async () => manager.rescan(),
    send: async (id: string, message: never) => manager.send(id, message),
    onEvent: (callback: (event: ConnectEvent) => void) => {
      listeners.add(callback);
      return () => {
        listeners.delete(callback);
      };
    },
  };

  void manager.start();
}

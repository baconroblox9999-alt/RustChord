// BitChord Connect cryptography, WebCrypto port of
// desktop/src/connect/crypto.ts, byte for byte what the phone's
// ConnectCrypto.kt does (shared test vector in crypto.test.ts).
//
// Pairing is an ephemeral P-256 ECDH whose six-digit code both screens show;
// the pairing key comes out of the same secret. Each connection derives one
// AES-256-GCM key per direction from it and both hellos' nonces; a frame is an
// 8-byte big-endian counter, then the sealed JSON and its tag.

const PAIR_CONTEXT = 'bitchord-connect/v1 pair';
const KEY_INFO = 'bitchord-connect/v1 key';
const SESSION_INFO = 'bitchord-connect/v1 session';
export const NONCE_BYTES = 16;
const TAG_BYTES = 16;

const te = new TextEncoder();

export function concat(...parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  const total = parts.reduce((n, p) => n + p.length, 0);
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

export function toHex(bytes: Uint8Array): string {
  return [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
}

export function b64encode(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(s);
}

export function b64decode(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export const nonce = (): Uint8Array => {
  const b = new Uint8Array(NONCE_BYTES);
  crypto.getRandomValues(b);
  return b;
};

export const randomId = (): string => {
  const b = new Uint8Array(12);
  crypto.getRandomValues(b);
  return toHex(b);
};

export interface KeyPair {
  privateKey: CryptoKey;
  pub: Uint8Array;
}

/** An ephemeral P-256 key pair: its public half as X9.62 uncompressed, 65 bytes. */
export async function generateKeyPair(): Promise<KeyPair> {
  const kp = await crypto.subtle.generateKey({ name: 'ECDH', namedCurve: 'P-256' }, true, ['deriveBits']);
  const pub = new Uint8Array(await crypto.subtle.exportKey('raw', kp.publicKey));
  return { privateKey: kp.privateKey, pub };
}

/** The shared X coordinate, 32 bytes. */
export async function agree(privateKey: CryptoKey, peerPub: Uint8Array): Promise<Uint8Array> {
  if (peerPub.length !== 65 || peerPub[0] !== 4) throw new Error('not an uncompressed P-256 point');
  const peer = await crypto.subtle.importKey(
    'raw',
    peerPub.slice().buffer as ArrayBuffer,
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    [],
  );
  const bits = await crypto.subtle.deriveBits({ name: 'ECDH', public: peer }, privateKey, 256);
  return new Uint8Array(bits);
}

export async function transcript(
  clientId: string,
  serverId: string,
  clientNonce: Uint8Array,
  serverNonce: Uint8Array,
  clientPub: Uint8Array,
  serverPub: Uint8Array,
): Promise<Uint8Array> {
  const zero = new Uint8Array([0]);
  const data = concat(
    te.encode(PAIR_CONTEXT),
    zero,
    te.encode(clientId),
    zero,
    te.encode(serverId),
    zero,
    clientNonce,
    serverNonce,
    clientPub,
    serverPub,
  );
  return new Uint8Array(await crypto.subtle.digest('SHA-256', data));
}

export async function pairingCode(shared: Uint8Array, script: Uint8Array): Promise<string> {
  const key = await crypto.subtle.importKey('raw', shared.slice().buffer as ArrayBuffer, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, script.slice().buffer as ArrayBuffer));
  const view = new DataView(mac.buffer, mac.byteOffset, 4);
  const n = view.getUint32(0, false) & 0x7fffffff;
  return String(n % 1_000_000).padStart(6, '0');
}

export async function hkdf(ikm: Uint8Array, salt: Uint8Array, info: string, length: number): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey('raw', ikm.slice().buffer as ArrayBuffer, 'HKDF', false, ['deriveBits']);
  const bits = await crypto.subtle.deriveBits(
    { name: 'HKDF', hash: 'SHA-256', salt: salt.slice().buffer as ArrayBuffer, info: te.encode(info) },
    key,
    length * 8,
  );
  return new Uint8Array(bits);
}

export const pairingKey = async (shared: Uint8Array, script: Uint8Array): Promise<Uint8Array> =>
  hkdf(shared, script, KEY_INFO, 32);

/** The dialler's sending key and the listener's, in that order. */
export async function sessionKeys(
  key: Uint8Array,
  clientNonce: Uint8Array,
  serverNonce: Uint8Array,
): Promise<[Uint8Array, Uint8Array]> {
  const okm = await hkdf(key, concat(clientNonce, serverNonce), SESSION_INFO, 64);
  return [okm.slice(0, 32), okm.slice(32, 64)];
}

function iv(counter: bigint): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(12);
  new DataView(out.buffer).setBigUint64(4, counter, false);
  return out;
}

/** One session's two directions: seals with a rising counter, opens only frames above the last. */
export class Channel {
  private sent = 0n;
  private received = 0n;
  private sendKeyCrypto: Promise<CryptoKey> | null = null;
  private receiveKeyCrypto: Promise<CryptoKey> | null = null;
  private sealChain: Promise<unknown> = Promise.resolve();

  constructor(
    private readonly sendKey: Uint8Array,
    private readonly receiveKey: Uint8Array,
  ) {}

  private skey(): Promise<CryptoKey> {
    this.sendKeyCrypto ??= crypto.subtle.importKey('raw', this.sendKey.slice().buffer as ArrayBuffer, 'AES-GCM', false, ['encrypt']);
    return this.sendKeyCrypto;
  }

  private rkey(): Promise<CryptoKey> {
    this.receiveKeyCrypto ??= crypto.subtle.importKey('raw', this.receiveKey.slice().buffer as ArrayBuffer, 'AES-GCM', false, ['decrypt']);
    return this.receiveKeyCrypto;
  }

  /** Seals are serialized so frames hit the wire in counter order. */
  seal(plain: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
    const run = this.sealChain.then(() => this.sealInner(plain));
    this.sealChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  private async sealInner(plain: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
    const counter = ++this.sent;
    const key = await this.skey();
    const ct = new Uint8Array(
      await crypto.subtle.encrypt({ name: 'AES-GCM', iv: iv(counter), tagLength: 128 }, key, plain.slice().buffer as ArrayBuffer),
    );
    const head = new Uint8Array(8);
    new DataView(head.buffer).setBigUint64(0, counter, false);
    return concat(head, ct);
  }

  /** Null for anything forged, damaged or replayed. */
  async open(frame: Uint8Array): Promise<Uint8Array | null> {
    if (frame.length < 8 + TAG_BYTES) return null;
    const view = new DataView(frame.buffer, frame.byteOffset, frame.byteLength);
    const counter = view.getBigUint64(0, false);
    if (counter <= this.received) return null;
    try {
      const key = await this.rkey();
      const plain = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: iv(counter), tagLength: 128 },
        key,
        frame.slice(8).buffer as ArrayBuffer,
      );
      this.received = counter;
      return new Uint8Array(plain);
    } catch {
      return null;
    }
  }
}

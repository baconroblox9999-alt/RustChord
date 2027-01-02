import { ArrowUpRight, ChevronsUpDown } from 'lucide-react';
import { useCallback, useState } from 'react';
import { Menu, MenuHeader, MenuItem, MenuSeparator } from '@/components/Menu';
import { PrefetchLink } from '@/components/PrefetchLink';
import { useRefreshYtAuth, useSelectChannel, useSetConnected, useSignOutYt, useYtAuth } from '@/extension/useYtAuth';
import { openSpotifySignIn, useSetSpotifyConnected, useSignOutSpotify, useSpotifyAuth } from '@/extension/useSpotifyAuth';

const SIGN_IN_URL = 'https://accounts.google.com/ServiceLogin?service=youtube&continue=https://music.youtube.com/';

// Two compact sign-in buttons side by side (Google + Spotify).
const googleBtn =
  'inline-flex h-9 min-w-0 flex-1 items-center justify-center gap-1.5 rounded-pill border border-black/10 bg-white px-2 type-[600_12px/16px] text-black shadow-[0_1px_4px_rgb(0_0_0/0.16)] transition-[filter,transform] duration-150 hover:brightness-95 active:scale-[0.98]';
const spotifyBtn =
  'inline-flex h-9 min-w-0 flex-1 items-center justify-center gap-1.5 rounded-pill border border-black/10 bg-[#1ed760] px-2 type-[600_12px/16px] text-black shadow-[0_1px_4px_rgb(0_0_0/0.16)] transition-[filter,transform] duration-150 hover:brightness-105 active:scale-[0.98] disabled:opacity-60';

function SpotifyIcon({ size = 16 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" className="flex-none" fill="#000">
      <path d="M12 0a12 12 0 1 0 0 24 12 12 0 0 0 0-24zm5.5 17.3a.75.75 0 0 1-1.02.25c-2.8-1.7-6.31-2.09-10.45-1.16a.75.75 0 0 1-.33-1.47c4.55-1.02 8.45-.56 11.55 1.36.34.2.45.68.25 1.02zm1.47-3.37a.94.94 0 0 1-1.28.32c-3.2-1.95-8.07-2.52-11.86-1.39a.94.94 0 0 1-.52-1.8c4.34-1.3 9.74-.65 13.34 1.59.42.26.56.84.32 1.28zm.1-3.5C15.3 8.2 8.98 7.85 5.16 9.02a1.13 1.13 0 0 1-.66-2.16c4.28-1.3 11.08-.9 15.28 1.57a1.13 1.13 0 0 1-1.16 1.97l.45.03z" />
    </svg>
  );
}

const pill =
  'self-start rounded-pill bg-key px-3.5 py-[5px] type-[600_13px/18px] text-white hover:brightness-[1.08] disabled:opacity-60';
const avatar = 'inline-grid flex-none place-items-center rounded-full bg-quinary object-cover type-[600_11px/1] text-secondary';

/** Four-colour Google "G" mark (matches Android sharedUi ic_google_g). */
function GoogleIcon({ size = 18 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 48 48" aria-hidden="true" className="flex-none">
      <path
        fill="#EA4335"
        d="M24,9.5c3.54,0 6.71,1.22 9.21,3.6l6.85,-6.85C35.9,2.38 30.47,0 24,0 14.62,0 6.51,5.38 2.56,13.22l7.98,6.19C12.43,13.72 17.74,9.5 24,9.5z"
      />
      <path
        fill="#4285F4"
        d="M46.98,24.55c0,-1.57 -0.15,-3.09 -0.38,-4.55H24v9.02h12.94c-0.58,2.96 -2.26,5.48 -4.78,7.18l7.73,6c4.51,-4.18 7.09,-10.36 7.09,-17.65z"
      />
      <path
        fill="#FBBC05"
        d="M10.53,28.59c-0.48,-1.45 -0.76,-2.99 -0.76,-4.59s0.27,-3.14 0.76,-4.59l-7.98,-6.19C0.92,16.46 0,20.12 0,24c0,3.88 0.92,7.54 2.56,10.78l7.97,-6.19z"
      />
      <path
        fill="#34A853"
        d="M24,48c6.48,0 11.93,-2.13 15.89,-5.81l-7.73,-6c-2.15,1.45 -4.92,2.3 -8.16,2.3 -6.26,0 -11.57,-4.22 -13.47,-9.91l-7.98,6.19C6.51,42.62 14.62,48 24,48z"
      />
    </svg>
  );
}

function Avatar({ src, name, size }: { src: string | null; name: string; size: number }) {
  return src ? (
    <img className={avatar} src={src} alt="" width={size} height={size} referrerPolicy="no-referrer" />
  ) : (
    <span className={avatar} style={{ width: size, height: size }} aria-hidden="true">
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
}

function SpotifyAvatar({ src, size }: { src: string | null; size: number }) {
  return src ? (
    <img className="flex-none rounded-full bg-[#1ed760] object-cover" src={src} alt="" width={size} height={size} referrerPolicy="no-referrer" />
  ) : (
    <span className="grid flex-none place-items-center rounded-full bg-[#1ed760]" style={{ width: size, height: size }} aria-hidden="true">
      <SpotifyIcon size={Math.round(size * 0.62)} />
    </span>
  );
}

/**
 * The sidebar's account control: avatar and name when signed in,
 * or a white "Continue with Google" capsule when signed out.
 *
 * There is no sign-in form (prompt §5.3): BitChord uses the YouTube session
 * this browser already has, through the extension. "Continue with Google" opens
 * Google's own sign-in; the extension notices the new session and this updates itself.
 */
export function AccountButton() {
  const status = useYtAuth();
  const spotifyStatus = useSpotifyAuth();
  const spotifySignedIn = spotifyStatus.state === 'ready' && spotifyStatus.auth.signedIn;
  const spotifyUser = spotifySignedIn ? spotifyStatus.auth.user : null;
  const spotifyChecking = spotifyStatus.state === 'checking';
  const select = useSelectChannel();
  const connect = useSetConnected();
  const refresh = useRefreshYtAuth();
  const signOutYt = useSignOutYt();
  const spotifyConnect = useSetSpotifyConnected();
  const spotifySignOut = useSignOutSpotify();
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [spotifyAnchor, setSpotifyAnchor] = useState<HTMLElement | null>(null);
  // A retry that still can't read the account: re-reading the same session
  // won't change that, so the button becomes Google's own sign-in instead.
  const [retryFailed, setRetryFailed] = useState(false);
  const close = useCallback(() => setAnchor(null), []);
  const closeSpotify = useCallback(() => setSpotifyAnchor(null), []);

  if (status.state !== 'ready') return null;
  const { auth } = status;

  // Keep both services reachable from the sidebar at every state: signing in
  // to one must never hide the other's control. A signed-in service shows its
  // account instead of a sign-in pill; clicking Spotify's account opens its own
  // menu, with the option to disconnect, just like the Google account above.
  const spotifyChip = spotifySignedIn ? (
    <>
      <button
        type="button"
        className="inline-flex h-9 min-w-0 flex-1 items-center gap-2 rounded-pill border border-[#1ed76066] bg-[#1ed7601f] px-2 type-[600_12px/16px] text-primary transition-colors duration-150 hover:bg-[#1ed76033] aria-expanded:bg-[#1ed76033]"
        title="Spotify account"
        aria-haspopup="menu"
        aria-expanded={spotifyAnchor !== null}
        onClick={(event) => {
          setAnchor(null);
          setSpotifyAnchor(spotifyAnchor ? null : event.currentTarget);
        }}
      >
        <SpotifyAvatar src={spotifyUser?.avatarUrl ?? null} size={22} />
        <span className="min-w-0 flex-1 truncate text-left">{spotifyUser?.name ?? 'Spotify'}</span>
      </button>
      {spotifyAnchor && (
        <Menu anchor={spotifyAnchor} placement="above-start" onClose={closeSpotify} label="Spotify account">
          <MenuHeader>Spotify</MenuHeader>
          <MenuItem
            checked
            icon={<SpotifyAvatar src={spotifyUser?.avatarUrl ?? null} size={20} />}
            onSelect={closeSpotify}
          >
            {spotifyUser?.name ?? 'Spotify'}
          </MenuItem>
          <MenuSeparator />
          <MenuItem
            destructive
            onSelect={() => {
              closeSpotify();
              spotifyConnect.mutate(false);
            }}
          >
            Disconnect from BitChord
          </MenuItem>
          <MenuItem
            destructive
            disabled={spotifySignOut.isPending}
            onSelect={() => {
              closeSpotify();
              spotifySignOut.mutate();
            }}
          >
            Sign Out
          </MenuItem>
        </Menu>
      )}
    </>
  ) : null;
  const spotifyDisconnected =
    spotifyStatus.state === 'ready' && spotifyStatus.auth.browserSignedIn && !spotifyStatus.auth.connected;
  const spotifyControl = spotifyChip ?? (
    <button
      type="button"
      className={spotifyBtn}
      // Still signed in to Spotify, only disconnected in BitChord: connect
      // again instead of opening Spotify's login window.
      onClick={spotifyDisconnected ? () => spotifyConnect.mutate(true) : openSpotifySignIn}
      title={spotifyDisconnected ? 'Connect Spotify' : 'Sign in to Spotify'}
      disabled={spotifyChecking || spotifyConnect.isPending}
    >
      <SpotifyIcon size={16} />
      <span className="truncate">{spotifyDisconnected ? 'Connect' : 'Spotify'}</span>
    </button>
  );
  const googleButton = (
    <a className={googleBtn} href={SIGN_IN_URL} target="_blank" rel="noreferrer" title="Sign in with Google">
      <GoogleIcon size={16} />
      <span className="truncate">Google</span>
    </a>
  );

  if (!auth.browserSignedIn) {
    return (
      <div className="flex w-full gap-2">
        {googleButton}
        {spotifyControl}
      </div>
    );
  }
  if (!auth.connected) {
    return (
      <div className="flex w-full flex-col gap-1.5">
        <button className={`${pill} w-full`} onClick={() => connect.mutate(true)} disabled={connect.isPending}>
          Connect YouTube Music
        </button>
        <div className="flex w-full">{spotifyControl}</div>
      </div>
    );
  }
  if (!auth.active) {
    // Signed in to the browser, but the account couldn't be read (the reason is on the Extension page).
    if (retryFailed) {
      return (
        <div className="flex w-full gap-2">
          <a
            className={googleBtn}
            href={SIGN_IN_URL}
            target="_blank"
            rel="noreferrer"
            title={auth.problem ?? undefined}
            onClick={() => setRetryFailed(false)}
          >
            <GoogleIcon size={16} />
            <span className="truncate">Google</span>
          </a>
          {spotifyControl}
        </div>
      );
    }
    return (
      <div className="flex w-full flex-col gap-1.5">
        <button
          className={`${pill} w-full`}
          title={auth.problem ?? undefined}
          onClick={() => refresh.mutate(undefined, { onSettled: (state) => setRetryFailed(!state?.active) })}
          disabled={refresh.isPending}
        >
          {refresh.isPending ? 'Reading account…' : 'Retry YouTube Sign-In'}
        </button>
        <div className="flex w-full">{spotifyControl}</div>
      </div>
    );
  }
  const active = auth.active;
  const multiple = auth.accounts.flatMap((a) => a.channels).length > 1;

  return (
    <>
      <div className="flex w-full min-w-0 flex-col gap-1.5">
        <button
          // Signed in: a 24px avatar and the name, opening the account menu.
          className="flex w-full min-w-0 items-center gap-2 rounded-nav px-1 py-1.5 text-start type-body-reduced text-primary hover:bg-quinary aria-expanded:bg-quinary"
          aria-haspopup="menu"
          aria-expanded={anchor !== null}
          onClick={(event) => setAnchor(anchor ? null : event.currentTarget)}
        >
          <Avatar src={active.avatarUrl} name={active.name} size={24} />
          <span className="min-w-0 flex-1 truncate">{active.name}</span>
          {multiple && <ChevronsUpDown size={14} strokeWidth={2} className="flex-none text-secondary" />}
        </button>
        <div className="flex w-full">{spotifyControl}</div>
      </div>
      {anchor && (
        <Menu anchor={anchor} placement="above-start" onClose={close} label="Account">
          {auth.accounts.map((account) => (
            <div key={account.authUser} role="group" aria-label={account.email ?? account.name}>
              <MenuHeader>{account.email ?? account.name}</MenuHeader>
              {account.channels.map((channel) => (
                <MenuItem
                  key={channel.id}
                  checked={channel.id === active.id}
                  icon={<Avatar src={channel.avatarUrl} name={channel.name} size={20} />}
                  trailing={channel.brand ? 'Brand' : undefined}
                  onSelect={() => {
                    close();
                    if (channel.id !== active.id) select.mutate(channel.id);
                  }}
                >
                  {channel.name}
                </MenuItem>
              ))}
            </div>
          ))}
          <MenuSeparator />
          <MenuItem
            onSelect={() => {
              close();
              window.open(SIGN_IN_URL.replace('ServiceLogin', 'AddSession'), '_blank', 'noreferrer');
            }}
            trailing={<ArrowUpRight size={13} />}
          >
            Add Account
          </MenuItem>
          <MenuItem
            destructive
            onSelect={() => {
              close();
              connect.mutate(false);
            }}
          >
            Disconnect from BitChord
          </MenuItem>
          <MenuItem
            destructive
            disabled={signOutYt.isPending}
            onSelect={() => {
              close();
              signOutYt.mutate();
            }}
          >
            Sign Out
          </MenuItem>
        </Menu>
      )}
    </>
  );
}

import { memo, useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowDownToLine, Home, RotateCw, Settings2, WifiOff } from "lucide-react";
import { motion } from "motion/react";
import { call } from "../api";
import { useActions, useAppState } from "../context";
import { IS_MAC } from "../platform";
import { SEARCH_PLAYLIST_ID, type PremiumView } from "../types";
import { useMenu } from "./Menu";
import { Thumbnail } from "./Thumbnail";

const SETTINGS_KEY = IS_MAC ? "⌘," : "Ctrl+,";

/** The current item's fill: one element that slides to whichever item is current. Memoised: a
 * `layoutId` element measures itself on every render, and the sidebar renders per download percent. */
const NavHighlight = memo(function NavHighlight() {
  return (
    <motion.span
      layoutId="nav-current"
      aria-hidden
      className="absolute inset-0 -z-10 rounded-xl bg-surface-2"
      transition={{ type: "spring", stiffness: 520, damping: 40, mass: 0.8 }}
    />
  );
});

/** Where downloads play from, Premium audio, and tidying up after synced playlists. */
function DownloadsSection() {
  const { downloads } = useAppState();
  const [premium, setPremium] = useState<PremiumView | null>(null);
  const [installing, setInstalling] = useState(false);
  const check = useCallback(() => void invoke<PremiumView>("premium_status").then(setPremium).catch(() => {}), []);
  useEffect(check, [check]);

  const install = async () => {
    setInstalling(true);
    // `call` toasts a failure; each step arrives as a `premium-step` toast meanwhile.
    await call("premium_install", {}, "Premium audio is set up — downloads get 256 kbps AAC");
    setInstalling(false);
    check();
  };

  return (
    <div className="mt-4 border-t border-white/5 px-3 pt-3 text-meta">
      <p className="pb-2 text-label font-semibold tracking-wider text-ink-faint uppercase">Downloads</p>
      <label className="flex cursor-pointer items-center justify-between gap-2 py-1 text-ink-dim">
        <span>Play from disk</span>
        <input
          type="checkbox"
          checked={downloads.offline || downloads.playDownloads}
          disabled={downloads.offline}
          onChange={(e) => void call("set_play_downloads", { on: e.target.checked })}
          className="accent-[var(--color-accent)]"
        />
      </label>
      <div className="flex items-center justify-between gap-2 py-1 text-ink-dim">
        <span>Premium audio</span>
        {premium === null ? (
          <span className="text-ink-ghost">…</span>
        ) : premium.ready ? (
          <span className="text-accent">256 kbps</span>
        ) : premium.canInstall ? (
          <button
            onClick={() => void install()}
            disabled={installing || downloads.offline}
            title="Fetches bgutil's token provider (2.0.2) and installs it with npm or deno"
            className="rounded-md px-1.5 py-0.5 text-accent hover:bg-surface-2 disabled:opacity-50"
          >
            {installing ? "Setting up…" : "Set up"}
          </button>
        ) : (
          <span className="truncate text-ink-ghost" title={premium.missing.join("\n")}>
            Unavailable
          </span>
        )}
      </div>
      {downloads.orphans > 0 && (
        <button
          onClick={() => void call("delete_orphans", {}, "Removed downloads no playlist holds any more")}
          className="mt-1 w-full rounded-md px-1.5 py-1 text-left text-accent hover:bg-surface-2"
          title="Downloads kept only for synced playlists that have since dropped them"
        >
          Remove {downloads.orphans} no longer in a synced playlist
        </button>
      )}
    </div>
  );
}

/** Home and the user's playlists. `loaded` tells "still fetching" from "you have none". */
export const PlaylistNav = memo(function PlaylistNav({
  loaded,
  onRetry,
}: {
  loaded: boolean;
  onRetry: (i: number) => void;
}) {
  const { playlists, route, downloads } = useAppState();
  const { navigate, menus } = useActions();
  const menu = useMenu();
  const selected = route.kind === "playlist" ? route.index : null;
  const home = route.kind === "home";
  const settings = route.kind === "settings";
  const shown = playlists.map((p, i) => ({ p, i })).filter(({ p }) => p.playlist_id !== SEARCH_PLAYLIST_ID);

  return (
    <nav aria-label="Library" className="thin-scrollbar m-3 w-60 flex-shrink-0 overflow-y-auto rounded-2xl p-2 select-none glass">
      {downloads.offline && (
        <p className="mb-2 flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-2 text-meta text-ink-dim" role="status">
          <WifiOff size={14} className="flex-shrink-0 text-accent" />
          Offline — playing downloads only
        </p>
      )}
      <button
        onClick={() => navigate({ kind: "home" })}
        aria-current={home ? "page" : undefined}
        className="nav-item"
      >
        {home && <NavHighlight />}
        <span className="flex h-7 w-7 flex-shrink-0 items-center justify-center rounded-md bg-surface-2">
          <Home size={14} />
        </span>
        <span className="min-w-0 flex-1 truncate">Home</span>
      </button>

      <p className="px-3 pt-4 pb-2 text-label font-semibold tracking-wider text-ink-faint uppercase">Playlists</p>
      {!loaded && shown.length === 0 && (
        <ul aria-busy aria-label="Loading playlists">
          {Array.from({ length: 6 }, (_, i) => (
            <li key={i} className="flex items-center gap-2.5 px-2 py-1.5" style={{ opacity: 1 - i * 0.13 }}>
              <span className="h-7 w-7 rounded-md bg-surface-2" />
              <span className="h-2.5 w-28 rounded bg-surface-2" />
            </li>
          ))}
        </ul>
      )}
      {loaded && shown.length === 0 && <p className="px-3 text-body text-ink-faint">No playlists yet.</p>}

      <ul className="stagger">
        {shown.map(({ p, i }) => (
          <li key={p.playlist_id} className="relative" onContextMenu={(e) => menu.show(e, menus.playlist(i))}>
            <button
              onClick={() => navigate({ kind: "playlist", index: i })}
              aria-current={selected === i ? "page" : undefined}
              className="nav-item"
            >
              {selected === i && <NavHighlight />}
              <Thumbnail srcs={[p.thumbnail]} className="h-7 w-7 flex-shrink-0 rounded-md" />
              <span className="min-w-0 flex-1 truncate">{p.title}</span>
              {downloads.synced.has(p.playlist_id) && (
                <ArrowDownToLine size={12} className="flex-shrink-0 text-ink-ghost" aria-label="Kept synced" />
              )}
              {p.count !== null && !p.failed && (
                <span className="font-mono text-label text-ink-ghost tabular-nums">{p.count}</span>
              )}
              {!p.loaded && !p.failed && <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-ink-ghost" aria-label="Loading" />}
            </button>
            {p.failed && (
              <button
                onClick={() => onRetry(i)}
                title="Couldn't load this playlist — try again"
                className="absolute top-1/2 right-2 flex -translate-y-1/2 items-center gap-1 rounded-md px-1.5 py-0.5 text-label text-accent hover:bg-surface-2"
              >
                <RotateCw size={11} /> Retry
              </button>
            )}
          </li>
        ))}
      </ul>
      <DownloadsSection />
      <button
        onClick={() => navigate({ kind: "settings" })}
        aria-current={settings ? "page" : undefined}
        className="nav-item mt-3"
      >
        {settings && <NavHighlight />}
        <span className="flex h-7 w-7 flex-shrink-0 items-center justify-center rounded-md bg-surface-2">
          <Settings2 size={14} />
        </span>
        <span className="min-w-0 flex-1 truncate">Settings</span>
        <span className="font-mono text-label text-ink-ghost">{SETTINGS_KEY}</span>
      </button>
    </nav>
  );
});

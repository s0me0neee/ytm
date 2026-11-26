export interface Artist {
  name: string;
  id: string | null;
}

export interface Album {
  name: string;
  id: string | null;
}

export interface Track {
  video_id: string | null;
  title: string | null;
  artists: Artist[];
  album: Album | null;
  duration: string | null;
  duration_seconds: number | null;
  thumbnail: string | null;
  set_video_id?: string | null;
}

export interface PlaylistView {
  playlist_id: string;
  title: string;
  count: number | null;
  loaded: boolean;
  failed: boolean;
  thumbnail: string | null;
}

export interface SearchResult {
  video_id: string;
  title: string;
  artist: string;
  album: string;
  duration: string;
  duration_seconds: number | null;
  kind: "Song" | "Video";
  video_type: string;
  thumbnail: string | null;
  artists: Artist[];
  album_id: string | null;
}

export interface SearchPage {
  songs: SearchResult[];
  videos: SearchResult[];
  albums: Card[];
  artists: Card[];
  /** The artist and album the query names, if any. */
  top: Card[];
}

export interface Suggestions {
  queries: string[];
  cards: Card[];
  songs: SearchResult[];
}

/** A library track a search matched, at its place in its playlist. */
export interface LibraryHit {
  playlist: number;
  song: number;
  track: Track;
}

export interface PlaybackStateView {
  elapsed: number;
  total: number;
  paused: boolean;
  loading: boolean;
  error: string | null;
  track: string | null;
  /** What is streaming, `Opus 266k`; null for a file or before it is known. */
  quality: string | null;
  playing: [number, number] | null;
  queue_position: number | null;
  queue_len: number;
  queue_revision: number;
  volume: number;
  effective_volume: number;
  muted: boolean;
  mode: string;
}

export interface PlayedTrack {
  track: Track;
  playlist_id: string | null;
  played_at: number;
}

export interface HistoryView {
  tracks: PlayedTrack[];
}

export interface LyricLineView {
  at: number;
  text: string;
}

export interface LyricsView {
  synced: boolean;
  lines: LyricLineView[];
  recordId: number;
  overridden: boolean;
}

export interface LyricsChoice {
  id: number;
  trackName: string;
  artistName: string;
  albumName: string;
  duration: number | null;
  synced: boolean;
  lineCount: number;
  timingMismatch: boolean;
}

/** `downloads_state` and the `downloads-changed` event. */
export interface DownloadsView {
  downloaded: string[];
  /** Video id → percent, for those in flight. */
  progress: Record<string, number>;
  /** Playlist ids kept synced. */
  synced: string[];
  /** Downloads synced playlists have since dropped. */
  orphans: number;
  playDownloads: boolean;
  offline: boolean;
}

export interface PremiumView {
  ready: boolean;
  /** Installing the provider is all that's missing. */
  canInstall: boolean;
  missing: string[];
}

export interface ConfigView {
  lyricsOffset: number;
  translateTo: string;
  aiAvailable: boolean;
}

export interface QueueEntry {
  qPos: number;
  playlist: number;
  song: number;
  title: string;
  artist: string;
  duration: string;
  thumbnail: string | null;
  videoId: string | null;
  current: boolean;
  track: Track | null;
}

export interface AlbumPage {
  browse_id: string;
  title: string;
  kind: string;
  year: string | null;
  artists: Artist[];
  thumbnail: string | null;
  tracks: Track[];
}

export interface Card {
  kind: "Album" | "Artist";
  id: string;
  title: string;
  subtitle: string;
  thumbnail: string | null;
}

export interface ArtistPage {
  channel_id: string;
  name: string;
  thumbnail: string | null;
  description: string | null;
  songs: Track[];
  shelves: { title: string; cards: Card[] }[];
}

/** What a menu action is aimed at; mirrors `actions::Target`. */
export type Target =
  | { kind: "library"; playlist: number; song: number }
  | { kind: "track"; track: Track }
  | { kind: "history"; index: number };

export interface Choice {
  value: string;
  label: string;
}

/** `config.toml` as written; mirrors `config::Settings`. */
export interface Settings {
  lyricsOffset: number;
  translateTo: string;
  aiTranslation: boolean;
  aiModel: string;
  aiKeyEnv: string;
  covers: boolean;
  autoReauth: boolean;
  cookieBrowser: string;
  limiter: boolean;
  headroomDb: number;
  premiumStreaming: boolean;
  normalize: boolean;
  loudnessTarget: number;
  /** Blank is the default folder. */
  downloadDir: string;
  premium: boolean;
}

export interface SettingsView {
  settings: Settings;
  /** Why the file couldn't be read; the page shows it and saves nothing over it. */
  error: string | null;
  path: string;
  defaultDownloadDir: string;
  languages: Choice[];
  browsers: Choice[];
  /** Whether the variable `aiKeyEnv` names is set for this process. */
  aiKeyFound: boolean;
  aiProvider: string;
  aiDefaultModel: string;
  maxLyricsOffset: number;
  minHeadroomDb: number;
  loudnessTargetRange: [number, number];
  /** The token provider is installed, which Premium streaming needs. */
  premiumInstalled: boolean;
}

export type TranslateMode = "off" | "free" | "ai";

export type Route =
  | { kind: "home" }
  | { kind: "playlist"; index: number }
  | { kind: "search"; query: string }
  | { kind: "album"; id: string }
  | { kind: "artist"; id: string }
  | { kind: "settings" };

/** The synthetic playlist search and radio tracks are filed under. */
export const SEARCH_PLAYLIST_ID = "__search__";
/** Liked Music, which is the like button rather than a playlist to add to. */
export const LIKED_PLAYLIST_ID = "LM";

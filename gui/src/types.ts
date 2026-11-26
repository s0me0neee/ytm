// The backend's types, generated from the Rust by `bun run bindings` (ts-rs).
export type { Album } from "./bindings/Album";
export type { AlbumPage } from "./bindings/AlbumPage";
export type { Artist } from "./bindings/Artist";
export type { ArtistPage } from "./bindings/ArtistPage";
export type { Card } from "./bindings/Card";
export type { Choice } from "./bindings/Choice";
export type { ConfigView } from "./bindings/ConfigView";
export type { DownloadsView } from "./bindings/DownloadsView";
export type { HistoryView } from "./bindings/HistoryView";
export type { LibraryHit } from "./bindings/LibraryHit";
export type { LyricLineView } from "./bindings/LyricLineView";
export type { LyricsChoiceView as LyricsChoice } from "./bindings/LyricsChoiceView";
export type { LyricsView } from "./bindings/LyricsView";
export type { PlaybackStateView } from "./bindings/PlaybackStateView";
export type { PlayedTrack } from "./bindings/PlayedTrack";
export type { PlaylistView } from "./bindings/PlaylistView";
export type { PremiumView } from "./bindings/PremiumView";
export type { QueueEntryView as QueueEntry } from "./bindings/QueueEntryView";
export type { SearchPage } from "./bindings/SearchPage";
export type { SearchResult } from "./bindings/SearchResult";
export type { Settings } from "./bindings/Settings";
export type { SettingsView } from "./bindings/SettingsView";
export type { Shelf } from "./bindings/Shelf";
export type { Suggestions } from "./bindings/Suggestions";
export type { Target } from "./bindings/Target";
export type { Track } from "./bindings/Track";
export type { TranslationView } from "./bindings/TranslationView";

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

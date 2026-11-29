import { Heart, Pause, Play, Repeat, Repeat1, Shuffle, SkipBack, SkipForward, Volume1, Volume2, VolumeX } from "lucide-react";
import { send } from "../api";
import type { PlaybackStateView } from "../types";
import { Slider } from "./Slider";
import { Tip } from "./Tip";

function modeIcon(mode: string, size: number) {
  const m = mode.toLowerCase();
  if (m.includes("shuffle")) return <Shuffle size={size} />;
  if (m.includes("single") || m.includes("one")) return <Repeat1 size={size} />;
  return <Repeat size={size} />;
}

/** The like button's heart: pops when liked, turns in when unliked. */
export function LikeIcon({ liked, size }: { liked: boolean; size: number }) {
  return (
    <span key={liked ? "liked" : "not"} className={liked ? "heart-pop" : "icon-swap"}>
      <Heart size={size} fill={liked ? "currentColor" : "none"} />
    </span>
  );
}

/** Mode, previous, play/pause, next — the bar's compact set or Now Playing's large one. */
export function Transport({ playback, large = false }: { playback: PlaybackStateView; large?: boolean }) {
  const cycling = playback.mode.toLowerCase().includes("cycle");
  const skip = large ? 22 : 18;
  return (
    <div className={`flex items-center ${large ? "gap-7" : "gap-4"}`}>
      <Tip label={`Play mode: ${playback.mode.replace(/^\S+\s+/, "")} (t)`}>
        <button
          onClick={() => send("cycle_mode")}
          className={cycling ? "text-ink-dim hover:text-ink" : "text-accent"}
        >
          <span key={playback.mode} className="icon-swap">
            {modeIcon(playback.mode, large ? 18 : 16)}
          </span>
        </button>
      </Tip>
      <Tip label="Previous (p)">
        <button onClick={() => send("prev")} className="text-ink-dim hover:text-ink active:scale-90">
          <SkipBack size={skip} fill="currentColor" />
        </button>
      </Tip>
      <Tip label={playback.paused ? "Play (Space)" : "Pause (Space)"}>
        <button
          onClick={() => send("play_pause")}
          className={`flex items-center justify-center rounded-full bg-ink text-bg hover:bg-white active:scale-95 ${
            large ? "h-14 w-14" : "h-8 w-8"
          }`}
        >
          <span key={playback.paused ? "play" : "pause"} className="icon-swap">
            {playback.paused ? (
              <Play size={large ? 24 : 15} fill="currentColor" />
            ) : (
              <Pause size={large ? 24 : 15} fill="currentColor" />
            )}
          </span>
        </button>
      </Tip>
      <Tip label="Next (n)">
        <button onClick={() => send("next")} className="text-ink-dim hover:text-ink active:scale-90">
          <SkipForward size={skip} fill="currentColor" />
        </button>
      </Tip>
    </div>
  );
}

/** Mute and the volume slider. */
export function Volume({ playback, width = "w-20" }: { playback: PlaybackStateView; width?: string }) {
  const level = playback.muted || playback.volume === 0 ? "mute" : playback.volume < 50 ? "low" : "high";
  const Icon = { mute: VolumeX, low: Volume1, high: Volume2 }[level];
  return (
    <div className="flex items-center gap-2">
      <Tip label={playback.muted ? "Unmute (m)" : "Mute (m)"}>
        <button onClick={() => send("toggle_mute")} className="text-ink-dim hover:text-ink">
          <span key={level} className="icon-swap">
            <Icon size={16} />
          </span>
        </button>
      </Tip>
      <Slider
        className={width}
        label="Volume"
        value={playback.volume}
        max={100}
        onChange={(v) => send("set_volume", { volume: Math.round(v) })}
      />
    </div>
  );
}

import { memo, useCallback, useEffect, useRef, useState, type ChangeEvent, type KeyboardEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, Check, FolderOpen, Minus, Plus, RotateCcw } from "lucide-react";
import { call } from "../api";
import { nativeMenu } from "../components/Menu";
import { IS_MAC } from "../platform";
import type { Choice, Settings, SettingsView } from "../types";

const OFFSET_STEP = 0.05;

function Section({ title, note, children }: { title: string; note?: ReactNode; children: ReactNode }) {
  return (
    <section className="mb-8">
      <h2 className="section-heading">{title}</h2>
      <div className="settings-group">{children}</div>
      {note && <p className="px-3 pt-2 text-meta text-ink-faint">{note}</p>}
    </section>
  );
}

function Row({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <div className="settings-row">
      <div className="min-w-0 flex-1">
        <p className="text-body text-ink">{label}</p>
        {hint && <p className="mt-0.5 text-meta text-ink-dim">{hint}</p>}
      </div>
      <div className="flex flex-shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

function Switch({ checked, onChange, label }: { checked: boolean; onChange: (on: boolean) => void; label: string }) {
  return <button role="switch" aria-checked={checked} aria-label={label} className="switch" onClick={() => onChange(!checked)} />;
}

function Select({ value, choices, onChange, empty }: { value: string; choices: Choice[]; onChange: (v: string) => void; empty?: string }) {
  return (
    <select value={value} onChange={(e) => onChange(e.target.value)} className="field w-56 py-1.5">
      {empty !== undefined && <option value="">{empty}</option>}
      {choices.map((c) => (
        <option key={c.value} value={c.value}>
          {c.label}
        </option>
      ))}
    </select>
  );
}

/** An input's text while it is edited: saved on Enter or on leaving the field, put back by Esc.
 * `commit` saves what was typed and returns the text to show after. */
function useDraft(saved: string, commit: (text: string) => string) {
  const [text, setText] = useState(saved);
  useEffect(() => setText(saved), [saved]);
  return {
    value: text,
    onChange: (e: ChangeEvent<HTMLInputElement>) => setText(e.target.value),
    onBlur: () => setText(commit(text)),
    onContextMenu: nativeMenu,
    onKeyDown: (e: KeyboardEvent<HTMLInputElement>) => {
      if (e.key === "Enter") e.currentTarget.blur();
      if (e.key === "Escape") setText(saved);
    },
  };
}

/** `n` in range, to the thousandth so float steps don't leave 0.15000000000000002. */
function clampTo(n: number, min: number, max: number): number {
  return Math.round(Math.min(max, Math.max(min, n)) * 1000) / 1000;
}

function TextField({
  value,
  onCommit,
  placeholder,
  className = "w-56",
}: {
  value: string;
  onCommit: (v: string) => void;
  placeholder?: string;
  className?: string;
}) {
  const draft = useDraft(value, (text) => {
    const trimmed = text.trim();
    if (trimmed !== value) onCommit(trimmed);
    return trimmed;
  });
  return <input {...draft} placeholder={placeholder} spellCheck={false} className={`field py-1.5 ${className}`} />;
}

/** A number kept in range; anything unreadable is put back. */
function NumberField({
  value,
  onCommit,
  min,
  max,
  step,
  suffix,
}: {
  value: number;
  onCommit: (v: number) => void;
  min: number;
  max: number;
  step: number;
  suffix: string;
}) {
  const draft = useDraft(String(value), (text) => {
    const n = Number.parseFloat(text);
    if (!Number.isFinite(n)) return String(value);
    const clamped = clampTo(n, min, max);
    if (clamped !== value) onCommit(clamped);
    return String(clamped);
  });
  return (
    <span className="flex items-center gap-1.5">
      <input
        {...draft}
        type="number"
        inputMode="decimal"
        min={min}
        max={max}
        step={step}
        className="field w-24 py-1.5 text-right font-mono tabular-nums"
      />
      <span className="min-w-6 text-meta text-ink-dim">{suffix}</span>
    </span>
  );
}

function offsetHint(offset: number): string {
  if (offset === 0) return "Lines appear when the record says they're sung.";
  const by = `${Math.abs(offset).toFixed(2)}s`;
  return offset < 0 ? `Lines appear ${by} early.` : `Lines appear ${by} late.`;
}

/** `config.toml`, the file both apps read, as a page. Each change is written as it is made. */
export const SettingsPage = memo(function SettingsPage() {
  const [view, setView] = useState<SettingsView | null>(null);
  const [savedAt, setSavedAt] = useState(0);
  // What the next save starts from, so two quick changes both land.
  const current = useRef<Settings | null>(null);

  const load = useCallback(() => {
    void invoke<SettingsView>("get_settings").then((v) => {
      current.current = v.settings;
      setView(v);
    });
  }, []);
  useEffect(load, [load]);

  const save = useCallback(
    async (patch: Partial<Settings>) => {
      if (!current.current) return;
      const next = { ...current.current, ...patch };
      current.current = next;
      setView((v) => v && { ...v, settings: next });
      const saved = await call<SettingsView>("save_settings", { settings: next });
      if (!saved) return load();
      current.current = saved.settings;
      setView(saved);
      setSavedAt(Date.now());
    },
    [load],
  );

  if (!view) return null;
  const s = view.settings;
  const reveal = () => void call("reveal_config");
  const revealLabel = IS_MAC ? "Show in Finder" : "Show file";

  return (
    <div className="max-w-3xl select-none">
      <div className="flex items-center gap-3 px-3 pt-1 pb-5">
        <h1 className="text-title font-bold tracking-tight text-ink">Settings</h1>
        {savedAt > 0 && (
          <span key={savedAt} className="saved-flash flex items-center gap-1 text-meta text-ink-dim">
            <Check size={13} /> Saved
          </span>
        )}
      </div>

      {view.error && (
        <div role="alert" className="mx-3 mb-6 flex items-center gap-3 rounded-2xl bg-accent/10 px-4 py-3">
          <AlertTriangle size={16} className="flex-shrink-0 text-accent" />
          <p className="min-w-0 flex-1 text-body text-ink">
            {view.error}. Fix it by hand — nothing here is saved over it.
          </p>
          <button onClick={reveal} className="btn btn-secondary flex-shrink-0">
            {revealLabel}
          </button>
        </div>
      )}

      <fieldset disabled={Boolean(view.error)} className="stagger min-w-0">
        <Section title="Lyrics">
          <Row label="Timing offset" hint={offsetHint(s.lyricsOffset)}>
            <button
              onClick={() => void save({ lyricsOffset: clampTo(s.lyricsOffset - OFFSET_STEP, -view.maxLyricsOffset, view.maxLyricsOffset) })}
              className="btn-icon"
              aria-label="Earlier"
            >
              <Minus size={14} />
            </button>
            <NumberField
              value={s.lyricsOffset}
              onCommit={(v) => void save({ lyricsOffset: v })}
              min={-view.maxLyricsOffset}
              max={view.maxLyricsOffset}
              step={OFFSET_STEP}
              suffix="s"
            />
            <button
              onClick={() => void save({ lyricsOffset: clampTo(s.lyricsOffset + OFFSET_STEP, -view.maxLyricsOffset, view.maxLyricsOffset) })}
              className="btn-icon"
              aria-label="Later"
            >
              <Plus size={14} />
            </button>
          </Row>
        </Section>

        <Section
          title="Translation"
          note="The free translator is Google's public endpoint. The AI one sends a song's lyrics to the provider and costs a fraction of a cent; it is only ever used when you press I."
        >
          <Row label="Translate lyrics into" hint="Shown under each line with i in Now Playing.">
            <Select value={s.translateTo} choices={view.languages} empty="Off" onChange={(v) => void save({ translateTo: v })} />
          </Row>
          <Row
            label="AI translation"
            hint={
              s.aiTranslation && !view.aiKeyFound ? (
                <span className="text-accent-2">
                  ${s.aiKeyEnv} isn't set for this app, so I falls back to the free translator.
                  {IS_MAC && " Opened from the Dock, the app doesn't see your shell's exports — start it from a terminal, or run launchctl setenv."}
                </span>
              ) : s.aiTranslation ? (
                `${view.aiProvider}, key from $${s.aiKeyEnv}.`
              ) : (
                "Offers I beside i: whole songs, translated with context."
              )
            }
          >
            <Switch label="AI translation" checked={s.aiTranslation} onChange={(on) => void save({ aiTranslation: on })} />
          </Row>
          {s.aiTranslation && (
            <>
              <Row label="API key variable" hint="The environment variable holding the key. DEEPSEEK_API_KEY switches to DeepSeek.">
                <TextField value={s.aiKeyEnv} onCommit={(v) => void save({ aiKeyEnv: v })} className="w-56 font-mono" />
              </Row>
              <Row label="Model" hint={`Blank uses ${view.aiDefaultModel}.`}>
                <TextField
                  value={s.aiModel}
                  placeholder={view.aiDefaultModel}
                  onCommit={(v) => void save({ aiModel: v || view.aiDefaultModel })}
                  className="w-56 font-mono"
                />
              </Row>
            </>
          )}
        </Section>

        <Section title="Audio">
          <Row
            label="Premium streaming"
            hint={
              view.premiumInstalled
                ? "Stream the 256 kbps formats when signed in. Falls back to the ~130 kbps ones if they can't be had."
                : "Needs the token provider: Set up, under Downloads in the sidebar."
            }
          >
            <Switch label="Premium streaming" checked={s.premiumStreaming} onChange={(on) => void save({ premiumStreaming: on })} />
          </Row>
          <Row
            label="Even out volume"
            hint="Turns loud songs down to the same loudness, by gain alone, so nothing is reshaped. Never turns a song up."
          >
            <Switch label="Even out volume" checked={s.normalize} onChange={(on) => void save({ normalize: on })} />
          </Row>
          {s.normalize && (
            <Row label="Target loudness" hint="-14 is what most streaming services use; nearer 0 keeps more of a loud master's level.">
              <NumberField
                value={s.loudnessTarget}
                onCommit={(v) => void save({ loudnessTarget: v })}
                min={view.loudnessTargetRange[0]}
                max={view.loudnessTargetRange[1]}
                step={1}
                suffix="LUFS"
              />
            </Row>
          )}
          <Row label="Limiter" hint="A safety net behind the gain: holds what is still over full scale instead of letting it clip.">
            <Switch label="Limiter" checked={s.limiter} onChange={(on) => void save({ limiter: on })} />
          </Row>
          {s.limiter && (
            <Row label="Ceiling" hint="How far below full scale peaks are held.">
              <NumberField
                value={s.headroomDb}
                onCommit={(v) => void save({ headroomDb: v })}
                min={view.minHeadroomDb}
                max={0}
                step={0.5}
                suffix="dB"
              />
            </Row>
          )}
        </Section>

        <Section title="Downloads" note="Applies to the next download. Songs already downloaded stay where they are.">
          <Row label="Folder" hint={s.downloadDir ? "~ is your home folder." : "The default."}>
            {s.downloadDir && (
              <button onClick={() => void save({ downloadDir: "" })} className="btn-icon" aria-label="Use the default folder">
                <RotateCcw size={14} />
              </button>
            )}
            <TextField
              value={s.downloadDir}
              placeholder={view.defaultDownloadDir}
              onCommit={(v) => void save({ downloadDir: v })}
              className="w-72"
            />
          </Row>
          <Row label="Premium audio" hint="Try the signed-in 256 kbps formats first. Needs the token provider from the sidebar's Set up.">
            <Switch label="Premium audio" checked={s.premium} onChange={(on) => void save({ premium: on })} />
          </Row>
        </Section>

        <Section title="Account">
          <Row label="Cookie browser" hint="Where your YouTube Music session is read from.">
            <Select value={s.cookieBrowser} choices={view.browsers} empty="Not chosen" onChange={(v) => void save({ cookieBrowser: v })} />
          </Row>
          <Row label="Renew the session by itself" hint="When the cookies expire, read them again from that browser instead of asking.">
            <Switch label="Renew the session by itself" checked={s.autoReauth} onChange={(on) => void save({ autoReauth: on })} />
          </Row>
        </Section>

        <Section title="Terminal app" note="Takes effect the next time the terminal app starts.">
          <Row label="Cover art" hint="In terminals that can draw images: kitty, Ghostty and WezTerm.">
            <Switch label="Cover art" checked={s.covers} onChange={(on) => void save({ covers: on })} />
          </Row>
        </Section>
      </fieldset>

      <div className="flex items-center gap-3 px-3 pb-4 text-meta text-ink-faint">
        <span className="min-w-0 truncate font-mono">{view.path}</span>
        <button onClick={reveal} className="btn btn-secondary flex-shrink-0 py-1">
          <FolderOpen size={13} /> {revealLabel}
        </button>
      </div>
    </div>
  );
});

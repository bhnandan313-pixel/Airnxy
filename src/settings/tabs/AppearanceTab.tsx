import { Layout, Palette, Power } from 'lucide-react';
import type {
  AppearanceSettings,
  AppSettingsUpdate,
} from '../../types/skydive';
import { ACCENT_PRESETS, clampPillOpacity } from '../settingsState';

export interface AppearanceTabProps {
  appearance: AppearanceSettings;
  busy?: boolean;
  onUpdateSettings: (patch: AppSettingsUpdate) => Promise<void> | void;
}

export function AppearanceTab({
  appearance,
  busy = false,
  onUpdateSettings,
}: AppearanceTabProps) {
  const opacityPct = Math.round(
    clampPillOpacity(appearance.pill_opacity) * 100,
  );

  return (
    <div className="space-y-4">
      {/* Pill Opacity & Accent Color */}
      <section className="openbot-card p-4">
        <div className="flex items-center gap-2">
          <Palette className="h-4 w-4 text-cyan-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            HUD Glass & Accent Theme
          </h3>
        </div>
        <p className="mt-0.5 text-xs text-slate-400">
          Customize the floating Skydive pill opacity and overlay highlight
          color.
        </p>

        <div className="mt-4 space-y-4">
          <label className="flex flex-col gap-2 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="font-medium text-slate-200">Pill Opacity</span>
              <span className="font-mono font-semibold text-cyan-300">
                {appearance.pill_opacity.toFixed(2)} ({opacityPct}%)
              </span>
            </div>
            <input
              type="range"
              min={0.4}
              max={1}
              step={0.02}
              value={appearance.pill_opacity}
              disabled={busy}
              aria-label="Pill opacity slider"
              onChange={(e) =>
                void onUpdateSettings({
                  appearance: {
                    pill_opacity: clampPillOpacity(Number(e.target.value)),
                  },
                })
              }
              className="w-full accent-cyan-400"
            />
            <div className="flex justify-between font-mono text-[10px] text-slate-500">
              <span>0.40</span>
              <span>0.92 default</span>
              <span>1.00</span>
            </div>
          </label>

          <div>
            <p className="mb-2 text-xs text-slate-400">Accent Color Preset</p>
            <div className="grid grid-cols-3 gap-2">
              {ACCENT_PRESETS.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  disabled={busy}
                  aria-pressed={appearance.accent_preset === preset.id}
                  onClick={() =>
                    void onUpdateSettings({
                      appearance: { accent_preset: preset.id },
                    })
                  }
                  className={`flex items-center gap-2.5 rounded-lg border px-3 py-2.5 text-xs font-medium transition duration-150 ${
                    appearance.accent_preset === preset.id
                      ? 'border-cyan-400/60 bg-cyan-500/10 text-slate-100'
                      : 'border-[#1F242E] bg-[#0B0D10] text-slate-300 hover:border-slate-600'
                  }`}
                >
                  <span
                    className="h-3.5 w-3.5 rounded-full ring-1 ring-white/25"
                    style={{ backgroundColor: preset.hex }}
                  />
                  <span>{preset.label}</span>
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* HUD Mode & Startup */}
      <section className="openbot-card space-y-2.5 p-4">
        <div className="flex items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3">
          <div className="flex items-center gap-2.5">
            <Layout className="h-4 w-4 text-cyan-400" />
            <div>
              <p className="text-xs font-medium text-slate-200">
                HUD Layout Mode
              </p>
              <p className="text-[11px] text-slate-400">
                Switch between compact bottom-center pill and expanded detail
                pill.
              </p>
            </div>
          </div>

          <div className="flex rounded-lg border border-[#1F242E] bg-[#12151B] p-0.5 text-xs">
            <button
              type="button"
              disabled={busy}
              aria-pressed={appearance.hud_compact}
              onClick={() =>
                void onUpdateSettings({ appearance: { hud_compact: true } })
              }
              className={`rounded-md px-2.5 py-1 font-medium transition duration-150 ${
                appearance.hud_compact
                  ? 'bg-cyan-500/20 text-cyan-200'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Compact
            </button>
            <button
              type="button"
              disabled={busy}
              aria-pressed={!appearance.hud_compact}
              onClick={() =>
                void onUpdateSettings({ appearance: { hud_compact: false } })
              }
              className={`rounded-md px-2.5 py-1 font-medium transition duration-150 ${
                !appearance.hud_compact
                  ? 'bg-cyan-500/20 text-cyan-200'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Expanded
            </button>
          </div>
        </div>

        <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
          <div className="flex items-center gap-2.5">
            <Power className="h-4 w-4 text-cyan-400" />
            <div>
              <p className="text-xs font-medium text-slate-200">
                Launch at Startup
              </p>
              <p className="text-[11px] text-slate-400">
                Automatically start Airnxy in the background when you sign in.
              </p>
            </div>
          </div>
          <input
            type="checkbox"
            checked={appearance.launch_at_startup}
            disabled={busy}
            aria-label="Launch at startup toggle"
            onChange={(e) =>
              void onUpdateSettings({
                appearance: { launch_at_startup: e.target.checked },
              })
            }
            className="h-4 w-4 accent-cyan-400"
          />
        </label>
      </section>
    </div>
  );
}

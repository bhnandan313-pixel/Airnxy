import { useState } from 'react';
import type { FormEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  ArrowUpRight,
  Circle,
  Eraser,
  GripHorizontal,
  MousePointerClick,
  Send,
  SlidersHorizontal,
  Sparkles,
} from 'lucide-react';
import type { AgentMode, MouseSpeed, OverlayTheme } from '../types/skydive';

const PRESET_ACCENTS = ['#22d3ee', '#34d399', '#f59e0b', '#f43f5e', '#a78bfa'];

export function HudApp() {
  const [prompt, setPrompt] = useState('');
  const [mode, setMode] = useState<AgentMode>('guide');
  const [mouseSpeed, setMouseSpeed] = useState<MouseSpeed>('default');
  const [showSettings, setShowSettings] = useState(false);
  const [theme, setTheme] = useState<OverlayTheme>({
    accent_color: '#22d3ee',
    text_color: '#f8fafc',
    bg_color: '#090d16',
  });

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    await invoke('run_guide_demo', { prompt, theme });
    setPrompt('');
  };

  const handleQuickArrow = async () => {
    // Pick a varied spot on the desktop so repeated clicks visibly draw new arrows
    const x = 180 + Math.random() * 640;
    const y = 220 + Math.random() * 520;
    await invoke('draw_arrow_note', {
      x,
      y,
      text:
        prompt.trim() ||
        'Skydive can point anywhere on your Windows screen & write live text!',
      theme,
      ttlMs: 14000,
    });
  };

  const handleQuickCircle = async () => {
    const x = 220 + Math.random() * 560;
    const y = 240 + Math.random() * 480;
    await invoke('draw_circle_highlight', {
      x,
      y,
      radiusPx: 52,
      label: 'Click inside this highlight',
      theme,
      ttlMs: 14000,
    });
  };

  const handleClear = async () => {
    await invoke('clear_overlay');
  };

  return (
    <div className="flex h-full w-full flex-col items-center p-2 select-none">
      {/* Main Floating Skydive Pill */}
      <div className="w-full max-w-[630px] rounded-2xl border border-slate-700/80 bg-slate-950/92 px-3 py-2 text-slate-100 shadow-[0_14px_40px_rgba(0,0,0,0.6)] backdrop-blur-xl">
        <div className="flex items-center gap-2">
          {/* Drag handle (lets you slide the pill anywhere on screen) */}
          <div
            data-tauri-drag-region
            title="Drag Skydive pill"
            className="flex cursor-grab items-center gap-1.5 rounded-lg px-1.5 py-1 text-slate-400 hover:bg-slate-800/70 hover:text-cyan-300 active:cursor-grabbing"
          >
            <GripHorizontal className="pointer-events-none h-4 w-4" />
            <span className="pointer-events-none text-[11px] font-bold tracking-wider text-cyan-400">
              SKYDIVE
            </span>
          </div>

          {/* Guide vs Act Mode Toggle */}
          <div className="flex rounded-lg border border-slate-800 bg-slate-900/90 p-0.5 text-[11px] font-medium">
            <button
              type="button"
              onClick={() => setMode('guide')}
              className={`flex items-center gap-1 rounded-md px-2 py-0.5 transition ${
                mode === 'guide'
                  ? 'bg-cyan-500/20 text-cyan-300'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <Sparkles className="h-3 w-3" />
              Guide
            </button>
            <button
              type="button"
              onClick={() => setMode('act')}
              className={`flex items-center gap-1 rounded-md px-2 py-0.5 transition ${
                mode === 'act'
                  ? 'bg-emerald-500/20 text-emerald-300'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <MousePointerClick className="h-3 w-3" />
              Act
            </button>
          </div>

          {/* Prompt Bar */}
          <form onSubmit={handleSubmit} className="flex flex-1 items-center gap-1.5">
            <input
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={
                mode === 'guide'
                  ? 'Ask Skydive to point & guide on screen…'
                  : 'Ask Skydive to act on your desktop…'
              }
              className="w-full rounded-lg border border-slate-800 bg-slate-900/80 px-2.5 py-1.5 text-xs text-white placeholder-slate-500 outline-none focus:border-cyan-500/70"
            />
            <button
              type="submit"
              title="Run Skydive Guide Demo"
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-cyan-500 text-slate-950 transition hover:bg-cyan-400"
            >
              <Send className="h-3.5 w-3.5" />
            </button>
          </form>

          {/* Settings toggle */}
          <button
            type="button"
            onClick={() => setShowSettings((v) => !v)}
            title="Overlay colors & mouse speed"
            className={`rounded-lg p-1.5 transition ${
              showSettings
                ? 'bg-slate-800 text-cyan-300'
                : 'text-slate-400 hover:bg-slate-800/70 hover:text-slate-200'
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Phase 1 Live Test Strip (tests click-through arrows & circles immediately) */}
        <div className="mt-2 flex items-center justify-between border-t border-slate-800/80 pt-1.5 text-[11px]">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={handleQuickArrow}
              className="flex items-center gap-1 rounded-md border border-slate-700/80 bg-slate-900 px-2 py-0.5 text-slate-200 hover:border-cyan-500/60 hover:text-cyan-300"
            >
              <ArrowUpRight className="h-3 w-3" />
              Draw Arrow
            </button>
            <button
              type="button"
              onClick={handleQuickCircle}
              className="flex items-center gap-1 rounded-md border border-slate-700/80 bg-slate-900 px-2 py-0.5 text-slate-200 hover:border-amber-500/60 hover:text-amber-300"
            >
              <Circle className="h-3 w-3" />
              Draw Circle
            </button>
            <button
              type="button"
              onClick={handleClear}
              className="flex items-center gap-1 rounded-md border border-slate-700/80 bg-slate-900 px-2 py-0.5 text-slate-300 hover:border-red-500/60 hover:text-red-300"
            >
              <Eraser className="h-3 w-3" />
              Clear
            </button>
          </div>
          <span className="font-mono text-[10px] text-slate-500">
            Ctrl+Space hide/show
          </span>
        </div>

        {/* Collapsible Settings Drawer (Overlay Colors + Mouse Speed) */}
        {showSettings && (
          <div className="mt-2 flex items-center justify-between gap-4 border-t border-slate-800/80 pt-2 text-[11px] text-slate-300">
            <div className="flex items-center gap-2">
              <span className="text-slate-400">Arrow Color</span>
              <div className="flex gap-1.5">
                {PRESET_ACCENTS.map((hex) => (
                  <button
                    key={hex}
                    type="button"
                    onClick={() => setTheme((t) => ({ ...t, accent_color: hex }))}
                    style={{ backgroundColor: hex }}
                    className={`h-4 w-4 rounded-full border-2 transition ${
                      theme.accent_color === hex
                        ? 'scale-110 border-white'
                        : 'border-transparent opacity-70 hover:opacity-100'
                    }`}
                  />
                ))}
              </div>
            </div>

            <div className="flex items-center gap-1.5">
              <span className="text-slate-400">Mouse</span>
              {(['slow', 'default', 'fast'] as MouseSpeed[]).map((spd) => (
                <button
                  key={spd}
                  type="button"
                  onClick={() => setMouseSpeed(spd)}
                  className={`rounded px-2 py-0.5 capitalize ${
                    mouseSpeed === spd
                      ? 'bg-cyan-500/20 text-cyan-300'
                      : 'bg-slate-900 text-slate-400 hover:text-slate-200'
                  }`}
                >
                  {spd}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

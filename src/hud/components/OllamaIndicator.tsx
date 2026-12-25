import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { OllamaStatusSnapshot } from '../../types/skydive';

export function OllamaIndicator({
  onClick,
}: {
  onClick?: () => void;
}) {
  const [status, setStatus] = useState<OllamaStatusSnapshot | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await invoke<OllamaStatusSnapshot>('ollama_status');
      setStatus(next);
    } catch {
      setStatus(null);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => {
      void refresh();
    }, 6000);
    const onUpdated = () => {
      void refresh();
    };
    window.addEventListener('airnxy:providers-updated', onUpdated);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('airnxy:providers-updated', onUpdated);
    };
  }, [refresh]);

  const state = !status
    ? 'checking'
    : !status.enabled
      ? 'disabled'
      : !status.connected
        ? 'offline'
        : !status.model_installed
          ? 'missing_model'
          : 'connected';

  const config = {
    checking: {
      label: 'OLLAMA',
      badge: 'border-slate-500/30 bg-slate-900/70 text-slate-400',
      dot: 'bg-slate-400',
      title: 'Checking local Ollama connection…',
    },
    disabled: {
      label: 'OLLAMA OFF',
      badge: 'border-slate-600/30 bg-slate-900/70 text-slate-400',
      dot: 'bg-slate-500',
      title: 'Ollama (Local GPU) is disabled in Settings → Providers',
    },
    offline: {
      label: 'OLLAMA OFFLINE',
      badge: 'border-rose-500/35 bg-rose-500/10 text-rose-300',
      dot: 'bg-rose-400 shadow-[0_0_8px_#fb7185]',
      title: `Ollama not reachable at ${status?.base_url ?? 'http://127.0.0.1:11434'}`,
    },
    missing_model: {
      label: 'OLLAMA · NO MODEL',
      badge: 'border-amber-400/35 bg-amber-500/10 text-amber-200',
      dot: 'bg-amber-400 shadow-[0_0_8px_#fbbf24]',
      title:
        status?.error ??
        `Ollama connected, pull ${status?.selected_model ?? 'qwen3.5:4b'}`,
    },
    connected: {
      label: status?.loaded_in_vram ? 'OLLAMA · GPU' : 'OLLAMA · READY',
      badge: 'border-emerald-400/35 bg-emerald-500/10 text-emerald-200',
      dot: 'bg-emerald-400 shadow-[0_0_10px_#34d399]',
      title: `Ollama Connected (${status?.base_url}) · ${status?.selected_model}${
        status?.loaded_in_vram ? ' [Loaded in VRAM]' : ''
      }`,
    },
  }[state];

  return (
    <button
      type="button"
      onClick={onClick}
      title={config.title}
      className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-[10px] font-bold tracking-wider transition hover:brightness-110 ${config.badge}`}
    >
      <span className={`h-1.5 w-1.5 rounded-full ${config.dot}`} />
      <span>{config.label}</span>
    </button>
  );
}

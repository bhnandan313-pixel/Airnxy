import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { CheckCircle2, ExternalLink, Settings2, XCircle } from 'lucide-react';
import type { ProvidersSnapshot } from '../../types/skydive';
import { selectPrimaryProvider } from '../hudState';

export function ProvidersPanel({
  onOpenSettings,
}: {
  onOpenSettings?: () => void;
}) {
  const [snapshot, setSnapshot] = useState<ProvidersSnapshot | null>(null);

  const refresh = useCallback(async () => {
    try {
      const snap = await invoke<ProvidersSnapshot>('get_providers_snapshot');
      setSnapshot(snap);
    } catch {
      setSnapshot(null);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleOpenWorkspaceSettings = async () => {
    if (onOpenSettings) {
      onOpenSettings();
      return;
    }
    try {
      await invoke('open_workspace_window', { tab: 'settings' });
    } catch {
      // ignore outside Tauri
    }
  };

  const primary = snapshot ? selectPrimaryProvider(snapshot) : null;
  const connectedCount =
    snapshot?.providers.filter((p) => p.enabled && p.connected).length ?? 0;

  return (
    <div className="flex items-center justify-between gap-3 rounded-2xl border border-white/10 bg-white/[0.03] px-3 py-2 text-xs text-slate-200">
      <div className="flex min-w-0 items-center gap-2">
        {primary ? (
          <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-emerald-400" />
        ) : (
          <XCircle className="h-3.5 w-3.5 shrink-0 text-rose-400" />
        )}
        <div className="min-w-0">
          <p className="truncate font-semibold text-slate-100">
            {primary
              ? `${primary.label} · ${primary.model}`
              : 'No active AI provider'}
          </p>
          <p className="text-[10px] text-slate-400">
            {snapshot
              ? `${connectedCount} connected · ${snapshot.auto_failover ? 'Auto-failover ON' : 'Failover OFF'}`
              : 'Configure providers, API keys & failover in Workspace'}
          </p>
        </div>
      </div>

      <button
        type="button"
        onClick={() => void handleOpenWorkspaceSettings()}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-cyan-400/35 bg-cyan-400/15 px-3 py-1 text-[11px] font-semibold text-cyan-200 transition hover:bg-cyan-400/25"
      >
        <Settings2 className="h-3 w-3" />
        Open Settings
        <ExternalLink className="h-2.5 w-2.5" />
      </button>
    </div>
  );
}

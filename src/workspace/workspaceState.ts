import type {
  ActionHistoryEntry,
  ActionSpeed,
  AgentMode,
  AnyMouseSpeed,
  FailoverToastPayload,
  ProviderConfig,
  ProviderKind,
  SavedWorkflow,
} from '../types/skydive';

export type WorkspaceTabId = 'home' | 'history' | 'workflows' | 'settings';

export interface WorkspaceTabMeta {
  id: WorkspaceTabId;
  label: string;
  shortLabel: string;
  description: string;
}

export const WORKSPACE_TABS: WorkspaceTabMeta[] = [
  {
    id: 'home',
    label: 'Home / HUD',
    shortLabel: 'Home',
    description: 'Command launcher, active provider & floating pill HUD',
  },
  {
    id: 'history',
    label: 'Action History',
    shortLabel: 'History',
    description: 'Timestamped agent runs, steps, latency & thumbnails',
  },
  {
    id: 'workflows',
    label: 'Saved Workflows',
    shortLabel: 'Workflows',
    description: 'Reusable Guide and Act automation macros',
  },
  {
    id: 'settings',
    label: 'Settings',
    shortLabel: 'Settings',
    description: 'Providers, routing, voice, safety & HUD appearance',
  },
];

export interface FailoverToastItem extends FailoverToastPayload {
  id: string;
  created_at_ms: number;
}

const VALID_TABS = new Set<WorkspaceTabId>([
  'home',
  'history',
  'workflows',
  'settings',
]);

export function normalizeWorkspaceTab(
  raw: string | null | undefined,
): WorkspaceTabId {
  if (!raw) return 'home';
  const cleaned = raw.trim().toLowerCase();
  if (cleaned === 'hud') return 'home';
  if (cleaned === 'macros') return 'workflows';
  if (VALID_TABS.has(cleaned as WorkspaceTabId)) {
    return cleaned as WorkspaceTabId;
  }
  return 'home';
}

export function resolveInitialWorkspaceTab(search: string): WorkspaceTabId {
  if (!search) return 'home';
  try {
    const params = new URLSearchParams(
      search.startsWith('?') ? search.slice(1) : search,
    );
    return normalizeWorkspaceTab(params.get('tab'));
  } catch {
    return 'home';
  }
}

export function pushFailoverToast(
  current: FailoverToastItem[],
  payload: FailoverToastPayload,
  nowMs = Date.now(),
  maxItems = 4,
): FailoverToastItem[] {
  const nextItem: FailoverToastItem = {
    ...payload,
    id: `failover-${nowMs}-${Math.random().toString(36).slice(2, 7)}`,
    created_at_ms: nowMs,
  };
  return [nextItem, ...current].slice(0, Math.max(1, maxItems));
}

export function dismissFailoverToast(
  current: FailoverToastItem[],
  id: string,
): FailoverToastItem[] {
  return current.filter((item) => item.id !== id);
}

export function formatProviderName(kind: ProviderKind | string): string {
  switch (kind) {
    case 'colab_tunnel':
      return 'Colab Tunnel';
    case 'ollama_local':
      return 'Ollama Vision';
    case 'github_copilot':
      return 'GitHub Copilot';
    case 'openrouter':
      return 'OpenRouter';
    case 'gemini':
      return 'Gemini API';
    case 'anthropic':
      return 'Anthropic';
    case 'opencode_zen':
      return 'OpenCode Zen';
    case 'opencode_local':
      return 'OpenCode Local';
    default:
      return kind;
  }
}

export function resolvePrimaryProvider(
  providers: ProviderConfig[],
): ProviderConfig | null {
  const sorted = [...providers].sort((a, b) => a.priority - b.priority);
  const connected = sorted.find((p) => p.enabled && p.connected);
  if (connected) return connected;
  return sorted.find((p) => p.enabled) ?? null;
}

export function normalizeSpeedLabel(speed: AnyMouseSpeed): {
  value: ActionSpeed;
  label: string;
} {
  if (speed === 'slow' || speed === 'deliberate') {
    return { value: 'deliberate', label: 'Deliberate' };
  }
  if (speed === 'fast') {
    return { value: 'fast', label: 'Fast' };
  }
  return { value: 'default', label: 'Default' };
}

export function formatRelativeTimestamp(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) {
    return 'Unknown time';
  }
  const d = new Date(timestampMs);
  if (Number.isNaN(d.getTime())) return 'Unknown time';
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  const hh = String(d.getHours()).padStart(2, '0');
  const min = String(d.getMinutes()).padStart(2, '0');
  const ss = String(d.getSeconds()).padStart(2, '0');
  return `${yyyy}-${mm}-${dd} ${hh}:${min}:${ss}`;
}

export function upsertHistoryEntry(
  entries: ActionHistoryEntry[],
  incoming: ActionHistoryEntry,
  maxEntries = 50,
): ActionHistoryEntry[] {
  const filtered = entries.filter((item) => item.id !== incoming.id);
  return [incoming, ...filtered].slice(0, maxEntries);
}

export function buildWorkflowDraftFromHistory(
  entry: ActionHistoryEntry,
): SavedWorkflow {
  const trimmedPrompt = entry.prompt.trim();
  const shortName =
    trimmedPrompt.length > 42
      ? `${trimmedPrompt.slice(0, 39)}...`
      : trimmedPrompt;
  return {
    id: '',
    name: shortName || 'Saved Workflow',
    description: `Saved from ${entry.mode.toUpperCase()} run (${entry.steps.length} step${entry.steps.length === 1 ? '' : 's'})`,
    prompt: entry.prompt,
    mode: entry.mode,
    created_at_ms: Date.now(),
    last_run_ms: entry.created_at_ms,
  };
}

export function createEmptyWorkflowDraft(mode: AgentMode = 'act'): SavedWorkflow {
  return {
    id: '',
    name: '',
    description: '',
    prompt: '',
    mode,
    created_at_ms: Date.now(),
    last_run_ms: null,
  };
}

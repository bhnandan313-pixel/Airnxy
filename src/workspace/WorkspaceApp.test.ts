import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type {
  ActionHistoryEntry,
  ProvidersSnapshot,
  SavedWorkflow,
} from '../types/skydive';
import { DEFAULT_APP_SETTINGS } from '../settings/settingsState';
import { WorkspaceApp } from './WorkspaceApp';
import { HistoryView } from './components/HistoryView';
import { HomeView } from './components/HomeView';
import { WorkflowsView } from './components/WorkflowsView';
import {
  buildWorkflowDraftFromHistory,
  dismissFailoverToast,
  normalizeSpeedLabel,
  normalizeWorkspaceTab,
  pushFailoverToast,
  resolveInitialWorkspaceTab,
  resolvePrimaryProvider,
  upsertHistoryEntry,
} from './workspaceState';

function makeSampleHistory(): ActionHistoryEntry[] {
  return [
    {
      id: 'run-1',
      prompt: 'Open browser and export billing CSV',
      mode: 'act',
      status: 'completed',
      total_latency_ms: 420,
      created_at_ms: 1_700_000_000_000,
      final_message: 'Exported billing.csv',
      steps: [
        {
          step_index: 1,
          tool_name: 'click_ref',
          summary: 'Clicked Export CSV button',
          provider: 'colab_tunnel',
          model: 'qwen4-35b',
          latency_ms: 118,
          ok: true,
          thumbnail_data_url: 'data:image/jpeg;base64,/9j/4AAQSkZJRg==',
          timestamp_ms: 1_700_000_000_100,
        },
      ],
    },
  ];
}

function makeSampleProviders(): ProvidersSnapshot {
  return {
    providers: [
      {
        id: 'colab_tunnel',
        label: 'Colab Tunnel',
        enabled: true,
        priority: 0,
        selected_model: 'qwen4-35b',
        vision_model: 'qwen4-35b',
        base_url: 'https://demo.trycloudflare.com/v1',
        has_secret: true,
        connected: true,
        last_latency_ms: 55,
      },
      {
        id: 'openrouter',
        label: 'OpenRouter',
        enabled: true,
        priority: 1,
        selected_model: 'openrouter/free',
        vision_model: 'qwen/qwen2.5-vl-72b-instruct:free',
        base_url: 'https://openrouter.ai/api/v1',
        has_secret: true,
        connected: true,
      },
    ],
    allow_paid_fallback: false,
    auto_failover: true,
    request_timeout_secs: 12,
    max_retries: 1,
  };
}

describe('workspaceState pure navigation, failover toast, and history/workflow controllers', () => {
  it('parses workspace ?tab= query param and normalizes aliases', () => {
    expect(resolveInitialWorkspaceTab('?tab=settings')).toBe('settings');
    expect(resolveInitialWorkspaceTab('?tab=history')).toBe('history');
    expect(resolveInitialWorkspaceTab('?tab=workflows')).toBe('workflows');
    expect(resolveInitialWorkspaceTab('?tab=hud')).toBe('home');
    expect(resolveInitialWorkspaceTab('?tab=macros')).toBe('workflows');
    expect(resolveInitialWorkspaceTab('?tab=unknown')).toBe('home');
    expect(normalizeWorkspaceTab(undefined)).toBe('home');
  });

  it('pushes and dismisses failover toasts cleanly with stack cap', () => {
    let stack = pushFailoverToast(
      [],
      {
        from_provider: 'colab_tunnel',
        to_provider: 'openrouter',
        model_used: 'qwen/qwen2.5-vl-72b-instruct:free',
        reason: '12s timeout',
        latency_ms: 12010,
      },
      1000,
      2,
    );
    stack = pushFailoverToast(
      stack,
      {
        from_provider: 'openrouter',
        to_provider: 'gemini',
        model_used: 'gemini-2.5-flash',
        reason: 'HTTP 429',
        latency_ms: 340,
      },
      2000,
      2,
    );
    stack = pushFailoverToast(
      stack,
      {
        from_provider: 'gemini',
        to_provider: 'ollama_local',
        model_used: 'qwen3.5:4b',
        reason: 'HTTP 503',
        latency_ms: 95,
      },
      3000,
      2,
    );

    expect(stack).toHaveLength(2);
    expect(stack[0].to_provider).toBe('ollama_local');
    expect(dismissFailoverToast(stack, stack[0].id)).toHaveLength(1);
  });

  it('deduplicates history updates and creates workflow drafts from history', () => {
    const initial = makeSampleHistory();
    const updated = upsertHistoryEntry(initial, {
      ...initial[0],
      status: 'aborted',
    });
    expect(updated).toHaveLength(1);
    expect(updated[0].status).toBe('aborted');

    const draft = buildWorkflowDraftFromHistory(initial[0]);
    expect(draft.prompt).toBe('Open browser and export billing CSV');
    expect(draft.mode).toBe('act');
    expect(draft.name).toContain('Open browser');
  });

  it('resolves primary connected provider, returns null when all disabled, and normalizes speed labels', () => {
    const primary = resolvePrimaryProvider(makeSampleProviders().providers);
    expect(primary?.id).toBe('colab_tunnel');

    const allDisabled = makeSampleProviders().providers.map((p) => ({
      ...p,
      enabled: false,
    }));
    expect(resolvePrimaryProvider(allDisabled)).toBeNull();

    expect(normalizeSpeedLabel('slow')).toEqual({
      value: 'deliberate',
      label: 'Deliberate',
    });
    expect(normalizeSpeedLabel('normal')).toEqual({
      value: 'default',
      label: 'Default',
    });
    expect(normalizeSpeedLabel('fast')).toEqual({
      value: 'fast',
      label: 'Fast',
    });
  });
});

describe('WorkspaceApp & Views renderToStaticMarkup', () => {
  const noop = () => {};

  it('renders WorkspaceApp dark rail navigation and failover toast stack', () => {
    const html = renderToStaticMarkup(
      createElement(WorkspaceApp, {
        initialTab: 'home',
        initialLoading: false,
        initialSettings: DEFAULT_APP_SETTINGS,
        initialProvidersSnapshot: makeSampleProviders(),
        initialHistory: makeSampleHistory(),
        initialWorkflows: [],
        initialFailoverToasts: [
          {
            id: 'toast-1',
            from_provider: 'colab_tunnel',
            to_provider: 'openrouter',
            model_used: 'qwen/qwen2.5-vl-72b-instruct:free',
            reason: 'Request timed out after 12s',
            latency_ms: 12004,
            created_at_ms: 1700000000000,
          },
        ],
      }),
    );

    expect(html).toContain('bg-[#0B0D10]');
    expect(html).toContain('Home / HUD');
    expect(html).toContain('Action History');
    expect(html).toContain('Saved Workflows');
    expect(html).toContain('Settings');
    expect(html).toContain('Summon Floating HUD');
    expect(html).toContain('Failover: Colab Tunnel → OpenRouter');
    expect(html).toContain('qwen/qwen2.5-vl-72b-instruct:free');
    expect(html).toContain('12004 ms');
  });

  it('renders HomeView with Guide/Act launcher, speed badge, and active provider card', () => {
    const html = renderToStaticMarkup(
      createElement(HomeView, {
        settings: {
          ...DEFAULT_APP_SETTINGS,
          safety: {
            ...DEFAULT_APP_SETTINGS.safety,
            action_speed: 'deliberate',
          },
        },
        providersSnapshot: makeSampleProviders(),
        recentHistory: makeSampleHistory(),
        onLaunchPrompt: noop,
        onSummonHud: noop,
        onNavigateTab: noop,
      }),
    );

    expect(html).toContain('Guide (Teach)');
    expect(html).toContain('Act');
    expect(html).toContain('Speed: Deliberate');
    expect(html).toContain('Active Primary Provider');
    expect(html).toContain('Colab Tunnel');
    expect(html).toContain('qwen4-35b');
  });

  it('renders HistoryView with step telemetry, latency ms, thumbnail, Re-run, and empty/skeleton states', () => {
    const populatedHtml = renderToStaticMarkup(
      createElement(HistoryView, {
        entries: makeSampleHistory(),
        onRerun: noop,
        onSaveAsWorkflow: noop,
        onClearHistory: noop,
      }),
    );

    expect(populatedHtml).toContain('Open browser and export billing CSV');
    expect(populatedHtml).toContain('completed');
    expect(populatedHtml).toContain('Colab Tunnel');
    expect(populatedHtml).toContain('qwen4-35b');
    expect(populatedHtml).toContain('118 ms');
    expect(populatedHtml).toContain('data:image/jpeg;base64,/9j/4AAQSkZJRg==');
    expect(populatedHtml).toContain('Save as Workflow');
    expect(populatedHtml).toContain('Re-run');

    const emptyHtml = renderToStaticMarkup(
      createElement(HistoryView, {
        entries: [],
        onRerun: noop,
        onSaveAsWorkflow: noop,
        onClearHistory: noop,
      }),
    );
    expect(emptyHtml).toContain('No action runs yet');

    const skeletonHtml = renderToStaticMarkup(
      createElement(HistoryView, {
        entries: [],
        loading: true,
        onRerun: noop,
        onSaveAsWorkflow: noop,
        onClearHistory: noop,
      }),
    );
    expect(skeletonHtml).toContain('aria-busy="true"');
  });

  it('renders WorkflowsView populated cards and empty state', () => {
    const workflows: SavedWorkflow[] = [
      {
        id: 'wf-1',
        name: 'Daily Standup Prep',
        description: 'Collect yesterday commits and open Slack',
        prompt: 'Summarize git log and open Slack #standup',
        mode: 'guide',
        created_at_ms: 1700000000000,
      },
    ];

    const populatedHtml = renderToStaticMarkup(
      createElement(WorkflowsView, {
        workflows,
        onSaveWorkflow: noop,
        onDeleteWorkflow: noop,
        onRunWorkflow: noop,
      }),
    );

    expect(populatedHtml).toContain('Daily Standup Prep');
    expect(populatedHtml).toContain('Run (Guide)');

    const emptyHtml = renderToStaticMarkup(
      createElement(WorkflowsView, {
        workflows: [],
        onSaveWorkflow: noop,
        onDeleteWorkflow: noop,
        onRunWorkflow: noop,
      }),
    );
    expect(emptyHtml).toContain('No saved workflows yet');
  });
});

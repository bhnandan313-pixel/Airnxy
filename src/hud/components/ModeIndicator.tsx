import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { Cpu, Eye, Globe, Sparkles, Zap } from 'lucide-react';
import type {
  AgentEvent,
  PerceptionMode,
  PerceptionRouteEvent,
} from '../../types/skydive';

interface ModeIndicatorProps {
  compact?: boolean;
}

const MODE_CONFIG: Record<
  PerceptionMode,
  {
    label: string;
    subtext: string;
    badgeColor: string;
    dotColor: string;
    Icon: typeof Globe;
  }
> = {
  browser: {
    label: 'AGENT BROWSER',
    subtext: 'CDP A11y DOM Mode',
    badgeColor: 'bg-cyan-500/10 text-cyan-300 border-cyan-500/30',
    dotColor: 'bg-cyan-400 shadow-[0_0_10px_#00f0ff]',
    Icon: Globe,
  },
  copilot: {
    label: 'OS COPILOT',
    subtext: 'Native UI Automation',
    badgeColor: 'bg-amber-500/10 text-amber-300 border-amber-500/30',
    dotColor: 'bg-amber-400 shadow-[0_0_10px_#f59e0b]',
    Icon: Cpu,
  },
  hybrid: {
    label: 'HYBRID ENGINE',
    subtext: 'Web + Native Pipeline',
    badgeColor: 'bg-violet-500/10 text-violet-300 border-violet-500/30 animate-pulse',
    dotColor: 'bg-violet-400 shadow-[0_0_10px_#a855f7]',
    Icon: Zap,
  },
  vision_fallback: {
    label: 'VISION FALLBACK',
    subtext: 'VLM Grounding',
    badgeColor: 'bg-rose-500/10 text-rose-300 border-rose-500/30',
    dotColor: 'bg-rose-400 shadow-[0_0_10px_#f43f5e]',
    Icon: Eye,
  },
  idle: {
    label: 'STANDBY',
    subtext: 'Ready to perceive',
    badgeColor: 'bg-slate-500/10 text-slate-300 border-slate-500/30',
    dotColor: 'bg-slate-400',
    Icon: Sparkles,
  },
};

export function ModeIndicator({ compact = false }: ModeIndicatorProps) {
  const [route, setRoute] = useState<PerceptionRouteEvent>({
    mode: 'copilot',
    target_app: 'Desktop',
    latency_ms: 0,
    active_ref_count: 0,
  });

  useEffect(() => {
    let active = true;

    const routeUnlisten = listen<PerceptionRouteEvent>(
      'perception_route_changed',
      (event) => {
        if (active) {
          setRoute(event.payload);
        }
      },
    );

    const agentUnlisten = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (active && payload.type === 'route_changed') {
          setRoute({
            mode: payload.mode,
            target_app: payload.target_app,
            latency_ms: payload.latency_ms,
            active_ref_count: payload.active_ref_count,
          });
        }
      },
    );

    return () => {
      active = false;
      void routeUnlisten.then((fn) => fn());
      void agentUnlisten.then((fn) => fn());
    };
  }, []);

  const config = MODE_CONFIG[route.mode] ?? MODE_CONFIG.copilot;
  const Icon = config.Icon;

  return (
    <div
      title={`${config.subtext} — ${route.target_app}`}
      className={`animate-skydive-pop inline-flex shrink-0 items-center gap-1.5 rounded-full border bg-slate-950/70 px-2.5 py-1 text-[10px] font-mono shadow-[0_8px_24px_rgba(0,0,0,0.45)] backdrop-blur-xl transition-all duration-300 ${config.badgeColor}`}
    >
      <span className={`h-1.5 w-1.5 rounded-full ${config.dotColor}`} />
      <Icon className="h-3 w-3 shrink-0" />
      <span className="font-bold tracking-wider">{config.label}</span>

      {!compact && (
        <>
          <span className="text-slate-600">|</span>
          <span className="max-w-[96px] truncate text-slate-300">
            {route.target_app}
          </span>
        </>
      )}

      {(route.mode === 'browser' || route.mode === 'hybrid') &&
        route.active_ref_count > 0 && (
          <span className="rounded bg-cyan-500/20 px-1.5 py-0.5 text-[9px] text-cyan-200">
            {route.active_ref_count} refs
          </span>
        )}

      {!compact && route.latency_ms > 0 && (
        <span className="text-[9px] text-slate-500">{route.latency_ms}ms</span>
      )}
    </div>
  );
}

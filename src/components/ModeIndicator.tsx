import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";

export type PerceptionMode = "browser" | "copilot" | "hybrid" | "vision_fallback";

export interface RoutePayload {
  mode: PerceptionMode;
  target_app: string;
  latency_ms?: number;
  active_ref_count?: number;
}

interface ModeIndicatorProps {
  compact?: boolean;
}

const MODE_CONFIG = {
  browser: {
    label: "AGENT BROWSER",
    subtext: "CDP A11y DOM Mode",
    badgeColor: "bg-cyan-500/10 text-cyan-400 border-cyan-500/30",
    dotColor: "bg-cyan-400 shadow-[0_0_10px_#00f0ff]",
    icon: (
      <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M21 12a9 9 0 01-9 9m9-9a9 9 0 00-9-9m9 9H3m9 9a9 9 0 01-9-9m9 9c1.657 0 3-4.03 3-9s-1.343-9-3-9m0 18c-1.657 0-3-4.03-3-9s1.343-9 3-9"
        />
      </svg>
    ),
  },
  copilot: {
    label: "OS COPILOT",
    subtext: "Native UI Automation",
    badgeColor: "bg-amber-500/10 text-amber-400 border-amber-500/30",
    dotColor: "bg-amber-400 shadow-[0_0_10px_#f59e0b]",
    icon: (
      <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M9.75 17L9 20l-1 1h8l-1-1-.75-3M3 13h18M5 17h14a2 2 0 002-2V5a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z"
        />
      </svg>
    ),
  },
  hybrid: {
    label: "HYBRID ENGINE",
    subtext: "Web + Native Pipeline",
    badgeColor: "bg-purple-500/10 text-purple-400 border-purple-500/30 animate-pulse",
    dotColor: "bg-purple-400 shadow-[0_0_10px_#a855f7]",
    icon: (
      <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M13 10V3L4 14h7v7l9-11h-7z"
        />
      </svg>
    ),
  },
  vision_fallback: {
    label: "VISION FALLBACK",
    subtext: "VLM Grounding",
    badgeColor: "bg-rose-500/10 text-rose-400 border-rose-500/30",
    dotColor: "bg-rose-400 shadow-[0_0_10px_#f43f5e]",
    icon: (
      <svg className="w-3.5 h-3.5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z"
        />
      </svg>
    ),
  },
} as const;

export const ModeIndicator: React.FC<ModeIndicatorProps> = ({ compact = false }) => {
  const [route, setRoute] = useState<RoutePayload>({
    mode: "copilot",
    target_app: "Desktop",
    latency_ms: 0,
    active_ref_count: 0,
  });

  useEffect(() => {
    let active = true;
    const unlistenPromise = listen<RoutePayload>("perception_route_changed", (event) => {
      if (active) {
        setRoute(event.payload);
      }
    });
    return () => {
      active = false;
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  const config = MODE_CONFIG[route.mode] ?? MODE_CONFIG.copilot;

  return (
    <div
      title={`${config.subtext} — ${route.target_app}`}
      className={`animate-skydive-pop inline-flex shrink-0 items-center gap-2 rounded-full border bg-slate-950/70 px-3 py-1.5 text-xs font-mono shadow-[0_8px_24px_rgba(0,0,0,0.45)] backdrop-blur-xl transition-all duration-300 ${config.badgeColor}`}
    >
      <div className="flex items-center gap-1.5">
        <span className={`w-2 h-2 rounded-full ${config.dotColor}`} />
        {config.icon}
        <span className="font-bold tracking-wider">{config.label}</span>
      </div>

      {!compact && (
        <>
          <span className="text-zinc-600">|</span>
          <span className="text-zinc-300 truncate max-w-[120px]">{route.target_app}</span>
        </>
      )}

      {route.mode === "browser" && (route.active_ref_count ?? 0) > 0 && (
        <span className="bg-cyan-500/20 text-cyan-300 px-1.5 py-0.5 rounded text-[10px]">
          {route.active_ref_count} refs
        </span>
      )}

      {!compact && route.latency_ms !== undefined && (
        <span className="text-zinc-500 text-[10px]">{route.latency_ms}ms</span>
      )}
    </div>
  );
};

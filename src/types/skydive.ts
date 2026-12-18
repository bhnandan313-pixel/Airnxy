export type AgentMode = 'guide' | 'act';
export type MouseSpeed = 'slow' | 'default' | 'fast';

export interface OverlayTheme {
  accent_color: string;
  text_color: string;
  bg_color: string;
}

export interface VisionCalloutPayload {
  label: string;
  norm_x: number;
  norm_y: number;
  screen_x: number;
  screen_y: number;
  active_app: string;
}

export type OverlayShape =
  | {
      kind: 'arrow_note';
      id: string;
      x: number;
      y: number;
      text: string;
      accent_color: string;
      text_color: string;
      bg_color: string;
      animate_typewriter: boolean;
      ttl_ms: number | null;
    }
  | {
      kind: 'circle_highlight';
      id: string;
      x: number;
      y: number;
      radius_px: number;
      label: string | null;
      accent_color: string;
      text_color: string;
      bg_color: string;
      ttl_ms: number | null;
    }
  | {
      kind: 'toast_banner';
      id: string;
      text: string;
      accent_color: string;
      text_color: string;
      bg_color: string;
      ttl_ms: number | null;
    };

export type OverlayEvent =
  | { action: 'add'; shape: OverlayShape }
  | { action: 'clear_all' };

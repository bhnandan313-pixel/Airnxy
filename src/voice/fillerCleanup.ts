const LEADING_FILLER_RE =
  /^(?:(?:u+m+|u+h+m*|e+r+m+|a+h+|h+m+|you\s+know|i\s+mean|basically|actually|so|like)(?:[\s,.;:!?-]+|$))+/i;

const HESITATION_SOUND_RE =
  /(?:,\s*|\b)(?:u+m+|u+h+m*|e+r+m+|a+h+|h+m+)\b[\s,.;:]*/gi;

const DISCOURSE_FILLER_RE =
  /(?:,\s*|\s+)(?:you\s+know|basically|actually)(?=\s*[,.;:!?]|\s+|$)|(?:,\s*like\s*,)/gi;

/**
 * Strips casual English hesitation sounds and filler phrases while preserving
 * the user's actual spoken intent and target identifiers.
 */
export function cleanTranscript(raw: string): string {
  if (!raw || typeof raw !== 'string') {
    return '';
  }

  let text = raw.trim().replace(/\s+/g, ' ');
  if (!text) return '';

  // Remove hesitation sounds anywhere (including surrounding comma pauses like ", uh,").
  text = text.replace(HESITATION_SOUND_RE, ' ').trim();

  // Remove mid-sentence discourse fillers ("you know", "basically", "actually", ", like,").
  text = text.replace(DISCOURSE_FILLER_RE, ' ').trim();

  // Strip leading discourse starters ("so ", "like ", "basically ", "actually ", etc.).
  text = text.replace(LEADING_FILLER_RE, '').trim();

  // Tidy spacing and stray leading/double punctuation.
  text = text
    .replace(/\s+([,.;:!?])/g, '$1')
    .replace(/^[\s,.;:-]+/, '')
    .replace(/,\s*,+/g, ',')
    .replace(/\s+/g, ' ')
    .trim();

  return text;
}

export function normalizeVoiceIntent(raw: string): {
  cleaned: string;
  isEmpty: boolean;
} {
  const cleaned = cleanTranscript(raw);
  return {
    cleaned,
    isEmpty: cleaned.length === 0,
  };
}

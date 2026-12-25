import { describe, expect, it } from 'vitest';
import { cleanTranscript, normalizeVoiceIntent } from './fillerCleanup';

describe('fillerCleanup', () => {
  it('removes leading and inline hesitation fillers while preserving intent', () => {
    expect(cleanTranscript('Um, uh, open Google Chrome')).toBe(
      'open Google Chrome',
    );
    expect(
      cleanTranscript('So, like, basically click the, uh, submit button'),
    ).toBe('click the submit button');
    expect(
      cleanTranscript('Erm ah you know actually search for flight tickets'),
    ).toBe('search for flight tickets');
  });

  it('preserves meaningful occurrences of "like" mid-sentence', () => {
    expect(cleanTranscript('uh click the like button')).toBe(
      'click the like button',
    );
    expect(cleanTranscript('So find apps like Notion and Obsidian')).toBe(
      'find apps like Notion and Obsidian',
    );
  });

  it('strips "uhm" variants while preserving real words like "err"', () => {
    expect(cleanTranscript('uhm, open terminal')).toBe('open terminal');
    expect(cleanTranscript('check, uhm, my calendar')).toBe(
      'check my calendar',
    );
    expect(cleanTranscript('err on the side of caution')).toBe(
      'err on the side of caution',
    );
  });

  it('returns empty string when transcript is only fillers', () => {
    expect(cleanTranscript('  um, uh... erm ah  ')).toBe('');
    expect(normalizeVoiceIntent('like, you know, um')).toEqual({
      cleaned: '',
      isEmpty: true,
    });
  });
});

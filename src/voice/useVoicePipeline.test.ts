import { describe, expect, it, vi } from 'vitest';
import { dispatchVoicePrompt } from './useVoicePipeline';

describe('useVoicePipeline dispatchVoicePrompt', () => {
  it('cleans fillers and invokes run_agent_prompt when idle or listening', async () => {
    const invokeSpy = vi.fn(async () => undefined);
    const res = await dispatchVoicePrompt({
      rawTranscript: 'Um, so basically open Notepad',
      mode: 'act',
      mouseSpeed: 'default',
      hudStatus: 'idle',
      invokeFn: invokeSpy as never,
    });

    expect(res).toEqual({
      dispatched: true,
      cleanedPrompt: 'open Notepad',
      command: 'run_agent_prompt',
    });
    expect(invokeSpy).toHaveBeenCalledWith('run_agent_prompt', {
      prompt: 'open Notepad',
      mode: 'act',
      mouseSpeed: 'default',
    });
  });

  it('dispatches interrupt_and_steer_agent when agent is thinking or acting', async () => {
    const invokeSpy = vi.fn(async () => undefined);

    const thinkingRes = await dispatchVoicePrompt({
      rawTranscript: 'uh actually click Cancel instead',
      mode: 'act',
      mouseSpeed: 'fast',
      hudStatus: 'thinking',
      invokeFn: invokeSpy as never,
    });
    expect(thinkingRes.command).toBe('interrupt_and_steer_agent');
    expect(thinkingRes.cleanedPrompt).toBe('click Cancel instead');
    expect(invokeSpy).toHaveBeenCalledWith('interrupt_and_steer_agent', {
      prompt: 'click Cancel instead',
      mode: 'act',
      mouseSpeed: 'fast',
    });

    const actingRes = await dispatchVoicePrompt({
      rawTranscript: 'erm actually open settings',
      mode: 'guide',
      mouseSpeed: 'deliberate',
      hudStatus: 'acting',
      invokeFn: invokeSpy as never,
    });
    expect(actingRes.command).toBe('interrupt_and_steer_agent');
    expect(invokeSpy).toHaveBeenLastCalledWith('interrupt_and_steer_agent', {
      prompt: 'open settings',
      mode: 'guide',
      mouseSpeed: 'deliberate',
    });
  });

  it('does not invoke backend when transcript contains only fillers', async () => {
    const invokeSpy = vi.fn(async () => undefined);
    const res = await dispatchVoicePrompt({
      rawTranscript: 'um uh erm you know',
      mode: 'guide',
      hudStatus: 'idle',
      invokeFn: invokeSpy as never,
    });
    expect(res).toEqual({
      dispatched: false,
      cleanedPrompt: '',
      command: null,
    });
    expect(invokeSpy).not.toHaveBeenCalled();
  });
});

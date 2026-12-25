import { describe, expect, it, vi } from 'vitest';
import {
  createSttEngine,
  LocalWhisperSttAdapter,
  WebSpeechSttAdapter,
  WhisperApiSttAdapter,
  type MediaRecorderLike,
  type SpeechRecognitionLike,
} from './sttEngine';

describe('sttEngine adapters', () => {
  it('streams interim transcripts and resolves final text in WebSpeechSttAdapter', async () => {
    let instance: SpeechRecognitionLike | null = null;
    class FakeRecognition implements SpeechRecognitionLike {
      lang = '';
      continuous = false;
      interimResults = false;
      onresult: SpeechRecognitionLike['onresult'] = null;
      onerror: SpeechRecognitionLike['onerror'] = null;
      onend: SpeechRecognitionLike['onend'] = null;
      constructor() {
        instance = this;
      }
      start() {
        // emit interim then final
        this.onresult?.({
          resultIndex: 0,
          results: [
            { isFinal: false, 0: { transcript: 'open' } },
          ] as unknown as ArrayLike<{
            isFinal: boolean;
            0: { transcript: string };
          }>,
        });
        this.onresult?.({
          resultIndex: 0,
          results: [
            { isFinal: true, 0: { transcript: 'open settings' } },
          ] as unknown as ArrayLike<{
            isFinal: boolean;
            0: { transcript: string };
          }>,
        });
      }
      stop() {
        this.onend?.();
      }
      abort() {}
    }

    const interimSpy = vi.fn();
    const finalSpy = vi.fn();
    const adapter = new WebSpeechSttAdapter({
      getSpeechRecognitionCtor: () => FakeRecognition,
    });

    await adapter.start(
      { language: 'en-US' },
      { onInterim: interimSpy, onFinal: finalSpy },
    );
    expect(instance).not.toBeNull();
    expect(interimSpy).toHaveBeenCalledWith('open');
    expect(interimSpy).toHaveBeenCalledWith('open settings');

    const result = await adapter.stop();
    expect(result).toBe('open settings');
    expect(finalSpy).toHaveBeenCalledWith('open settings');
  });

  it('records audio and calls transcribe_audio for whisper_api and whisper_local', async () => {
    const invokeSpy = vi.fn(async () => '  check my inbox  ');
    const createMediaRecorder = (): MediaRecorderLike => {
      const rec: MediaRecorderLike = {
        mimeType: 'audio/webm',
        state: 'recording',
        ondataavailable: null,
        onstop: null,
        onerror: null,
        start() {
          rec.ondataavailable?.({
            data: new Blob(['abc'], { type: 'audio/webm' }),
          });
        },
        stop() {
          (rec as { state: string }).state = 'inactive';
          rec.onstop?.();
        },
      };
      return rec;
    };

    const apiAdapter = new WhisperApiSttAdapter({
      invokeFn: invokeSpy as never,
      createMediaRecorder,
    });
    await apiAdapter.start(
      {
        language: 'en-US',
        endpoint: 'https://api.openai.com/v1/audio/transcriptions',
        stream: {} as MediaStream,
      },
      {},
    );
    const apiText = await apiAdapter.stop();
    expect(apiText).toBe('check my inbox');
    expect(invokeSpy).toHaveBeenCalledWith(
      'transcribe_audio',
      expect.objectContaining({
        engine: 'whisper_api',
        mimeType: 'audio/webm',
        language: 'en-US',
      }),
    );

    const localAdapter = new LocalWhisperSttAdapter({
      invokeFn: invokeSpy as never,
      createMediaRecorder,
    });
    await localAdapter.start(
      {
        language: 'en-GB',
        endpoint: 'http://127.0.0.1:8178/inference',
        stream: {} as MediaStream,
      },
      {},
    );
    const localText = await localAdapter.stop();
    expect(localText).toBe('check my inbox');
    expect(invokeSpy).toHaveBeenLastCalledWith(
      'transcribe_audio',
      expect.objectContaining({
        engine: 'whisper_local',
        endpoint: 'http://127.0.0.1:8178/inference',
        language: 'en-GB',
      }),
    );

    expect(createSttEngine('whisper_api').kind).toBe('whisper_api');
    expect(createSttEngine('whisper_local').kind).toBe('whisper_local');
    expect(createSttEngine('web_speech').kind).toBe('web_speech');
  });
});

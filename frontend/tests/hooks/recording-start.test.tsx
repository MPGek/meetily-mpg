// recording-start spec: one start command per burst of start requests, and a
// "Recording already in progress" reply is a no-op, not a failure.
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { act, create, type ReactTestRenderer } from 'react-test-renderer';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// No DOM here: the hook needs window events and sessionStorage only.
const hadWindow = 'window' in globalThis;
const store = new Map<string, string>();
const fakeWindow = Object.assign(new EventTarget(), {
  sessionStorage: {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => { store.set(k, v); },
    removeItem: (k: string) => { store.delete(k); },
  },
});
const g = globalThis as Record<string, unknown>;
if (!hadWindow) {
  g.window = fakeWindow;
  g.sessionStorage = fakeWindow.sessionStorage;
}

// Bun shares module mocks between test files; restore the originals after this suite.
const originals = {
  recordingState: { ...await import('../../src/contexts/RecordingStateContext') },
  transcripts: { ...await import('../../src/contexts/TranscriptContext') },
  sidebar: { ...await import('../../src/components/Sidebar/SidebarProvider') },
  config: { ...await import('../../src/contexts/ConfigContext') },
  service: { ...await import('../../src/services/recordingService') },
  transcriptIpc: { ...await import('../../src/lib/ipc/transcript') },
  diarization: { ...await import('../../src/lib/diarization') },
  analytics: { ...await import('../../src/lib/analytics') },
  notification: { ...await import('../../src/lib/recordingNotification') },
  toast: { ...await import('sonner') },
};
afterAll(() => {
  if (!hadWindow) {
    delete g.window;
    delete g.sessionStorage;
  }
  mock.module('../../src/contexts/RecordingStateContext', () => originals.recordingState);
  mock.module('../../src/contexts/TranscriptContext', () => originals.transcripts);
  mock.module('../../src/components/Sidebar/SidebarProvider', () => originals.sidebar);
  mock.module('../../src/contexts/ConfigContext', () => originals.config);
  mock.module('../../src/services/recordingService', () => originals.service);
  mock.module('../../src/lib/ipc/transcript', () => originals.transcriptIpc);
  mock.module('../../src/lib/diarization', () => originals.diarization);
  mock.module('../../src/lib/analytics', () => originals.analytics);
  mock.module('../../src/lib/recordingNotification', () => originals.notification);
  mock.module('sonner', () => originals.toast);
});

const { RecordingStatus } = originals.recordingState;
const statuses: string[] = [];
const setStatus = mock((status: string) => { statuses.push(status); });
mock.module('../../src/contexts/RecordingStateContext', () => ({
  ...originals.recordingState,
  useRecordingState: () => ({ setStatus }),
}));
mock.module('../../src/contexts/TranscriptContext', () => ({
  useTranscripts: () => ({ clearTranscripts() {}, setMeetingTitle() {} }),
}));
mock.module('../../src/components/Sidebar/SidebarProvider', () => ({
  useSidebar: () => ({ setIsMeetingActive() {} }),
}));
mock.module('../../src/contexts/ConfigContext', () => ({
  useConfig: () => ({ selectedDevices: { micDevice: 'mic', systemDevice: 'sys' } }),
}));

let backendStart: () => Promise<void>;
const startRecordingWithDevices = mock(() => backendStart());
mock.module('../../src/services/recordingService', () => ({
  recordingService: { startRecordingWithDevices },
}));
let modelReady = { ready: true, downloading: false, provider: 'parakeet' };
mock.module('../../src/lib/ipc/transcript', () => ({
  checkActiveTranscriptionModelReady: async () => modelReady,
}));
mock.module('../../src/lib/diarization', () => ({
  loadDiarizationSettings: () => ({ enabled: false, diarizationMode: 'off', maxSpeakers: 0 }),
}));
mock.module('../../src/lib/analytics', () => ({ default: { trackButtonClick() {} } }));
mock.module('../../src/lib/recordingNotification', () => ({ showRecordingNotification: async () => {} }));
mock.module('sonner', () => ({ toast: { info() {}, error() {} } }));
const alertSpy = mock(() => {});
(globalThis as { alert?: unknown }).alert = alertSpy;

const { useRecordingStart } = await import('../../src/hooks/useRecordingStart');

const setIsRecording = mock((_value: boolean) => {});
let start: () => Promise<void>;
function Harness() {
  start = useRecordingStart(false, setIsRecording).handleRecordingStart;
  return null;
}

function deferred() {
  let resolve!: () => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

let renderer: ReactTestRenderer | null = null;
async function mount() {
  await act(async () => { renderer = create(<Harness />); });
}

afterEach(async () => {
  await act(async () => { renderer?.unmount(); });
  renderer = null;
});

beforeEach(() => {
  statuses.length = 0;
  setStatus.mockClear();
  setIsRecording.mockClear();
  startRecordingWithDevices.mockClear();
  alertSpy.mockClear();
  modelReady = { ready: true, downloading: false, provider: 'parakeet' };
  backendStart = async () => {};
});

describe('useRecordingStart', () => {
  test('a burst of starts from the button and the sidebar sends one backend start', async () => {
    const backend = deferred();
    backendStart = () => backend.promise;
    await mount();

    let first!: Promise<void>;
    await act(async () => {
      first = start();
      void start();
      window.dispatchEvent(new CustomEvent('start-recording-from-sidebar'));
    });
    expect(statuses[0]).toBe(RecordingStatus.STARTING);

    await act(async () => { backend.resolve(); await first; });
    expect(startRecordingWithDevices).toHaveBeenCalledTimes(1);
    expect(setIsRecording).toHaveBeenCalledWith(true);
  });

  test('STARTING is set before the model check answers', async () => {
    await mount();
    const pending = start();
    expect(statuses).toEqual([RecordingStatus.STARTING]);
    await act(async () => { await pending; });
  });

  test('a model that is not ready ends in IDLE and frees the guard', async () => {
    modelReady = { ready: false, downloading: false, provider: 'parakeet' };
    await mount();
    await act(async () => { await start(); });
    expect(statuses.at(-1)).toBe(RecordingStatus.IDLE);
    expect(startRecordingWithDevices).not.toHaveBeenCalled();

    modelReady = { ready: true, downloading: false, provider: 'parakeet' };
    await act(async () => { await start(); });
    expect(startRecordingWithDevices).toHaveBeenCalledTimes(1);
  });

  test('a failed start ends in ERROR, rethrows, and frees the guard', async () => {
    backendStart = async () => { throw new Error('Failed to start recording: no microphone'); };
    await mount();
    await act(async () => { await expect(start()).rejects.toThrow('no microphone'); });
    expect(statuses.at(-1)).toBe(RecordingStatus.ERROR);
    expect(setIsRecording).toHaveBeenCalledWith(false);

    backendStart = async () => {};
    await act(async () => { await start(); });
    expect(startRecordingWithDevices).toHaveBeenCalledTimes(2);
  });

  test('"Recording already in progress" is a no-op', async () => {
    backendStart = async () => { throw 'Recording already in progress'; };
    await mount();
    await act(async () => { await start(); });
    expect(statuses).not.toContain(RecordingStatus.ERROR);
    expect(setIsRecording).not.toHaveBeenCalledWith(false);
    expect(alertSpy).not.toHaveBeenCalled();
  });

  test('a duplicate from the sidebar path does not alert', async () => {
    backendStart = async () => { throw new Error('Recording already in progress'); };
    await mount();
    await act(async () => {
      window.dispatchEvent(new CustomEvent('start-recording-from-sidebar'));
      await new Promise(r => setTimeout(r, 0));
    });
    expect(startRecordingWithDevices).toHaveBeenCalledTimes(1);
    expect(alertSpy).not.toHaveBeenCalled();
    expect(statuses).not.toContain(RecordingStatus.ERROR);
  });
});

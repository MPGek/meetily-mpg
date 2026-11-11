import { beforeEach, describe, expect, mock, test } from "bun:test";

const invoke = mock(async (_cmd: string, _args?: unknown): Promise<unknown> => undefined);
mock.module("@tauri-apps/api/core", () => ({ invoke }));
mock.module("@tauri-apps/api/event", () => ({ listen: mock(async () => () => {}), emit: mock(async () => {}) }));

const values = new Map<string, string>();
const storage = {
  getItem: (k: string) => values.get(k) ?? null,
  setItem: (k: string, v: string) => void values.set(k, v),
  removeItem: (k: string) => void values.delete(k),
  clear: () => values.clear(),
};
Object.defineProperty(globalThis, "window", { configurable: true, value: { localStorage: storage } });
Object.defineProperty(globalThis, "localStorage", { configurable: true, value: storage });

const diarization = await import("../../src/lib/diarization");

beforeEach(() => {
  values.clear();
  invoke.mockReset();
});

describe("teams speaker names setting (teams-ui-speaker-names 4.2)", () => {
  test("is unset, and therefore off, by default", () => {
    expect(diarization.loadClusteringSettings().teamsSpeakerNames).toBeNull();
  });

  test("a saved value is synced to the backend command", async () => {
    diarization.saveClusteringSettings({ teamsSpeakerNames: true });
    expect(diarization.loadClusteringSettings().teamsSpeakerNames).toBe(true);

    await diarization.syncClusteringSettingsToBackend();

    expect(invoke).toHaveBeenCalledTimes(1);
    const [cmd, args] = invoke.mock.calls[0];
    expect(cmd).toBe("set_diarization_clustering_settings");
    expect((args as { teamsSpeakerNames?: boolean | null }).teamsSpeakerNames).toBe(true);
  });

  test("clearing it removes the key", () => {
    diarization.saveClusteringSettings({ teamsSpeakerNames: true });
    diarization.saveClusteringSettings({ teamsSpeakerNames: null });
    expect(values.has(diarization.DIARIZATION_CLUSTERING_KEYS.teamsSpeakerNames)).toBe(false);
  });
});

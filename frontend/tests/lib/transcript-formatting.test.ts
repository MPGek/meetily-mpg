import { describe, expect, test } from "bun:test";
import { dedupeAndInsertTranscript, formatTranscriptForClipboard } from "../../src/lib/transcript-formatting";
import type { Transcript } from "../../src/types";

const t = (id: string, text: string, timestamp: string, sequence_id?: number, audio_start_time?: number): Transcript =>
  ({ id, text, timestamp, sequence_id, audio_start_time });

describe("dedupeAndInsertTranscript", () => {
  test("appends a new transcript and keeps the list sorted by sequence_id", () => {
    const prev = [t("1", "a", "10:00:00", 1), t("3", "c", "10:00:02", 3)];
    const next = dedupeAndInsertTranscript(prev, t("2", "b", "10:00:01", 2));
    expect(next.map((x) => x.id)).toEqual(["1", "2", "3"]);
    expect(prev).toHaveLength(2);
  });

  test("a missing sequence_id sorts as 0", () => {
    const next = dedupeAndInsertTranscript([t("1", "a", "10:00:00", 1)], t("x", "b", "10:00:01"));
    expect(next.map((x) => x.id)).toEqual(["x", "1"]);
  });

  test("a transcript with the same text and timestamp is dropped and prev is returned", () => {
    const prev = [t("1", "a", "10:00:00", 1)];
    const next = dedupeAndInsertTranscript(prev, t("9", "a", "10:00:00", 9));
    expect(next).toBe(prev);
  });

  test("same text with a different timestamp is not a duplicate", () => {
    const next = dedupeAndInsertTranscript([t("1", "a", "10:00:00", 1)], t("2", "a", "10:00:05", 2));
    expect(next).toHaveLength(2);
  });
});

const row = (start: number, text: string, extra: Partial<Transcript>): Transcript =>
  ({ id: `${start}`, text, timestamp: "x", audio_start_time: start, ...extra });
const mic = (start: number, text: string, extra: Partial<Transcript> = {}) =>
  row(start, text, { source_device: "Microphone", ...extra });
const sys = (start: number, text: string, extra: Partial<Transcript> = {}) =>
  row(start, text, { source_device: "System", ...extra });

describe("formatTranscriptForClipboard", () => {
  test("legacy rows: one unlabeled [MM:SS] text line each, never merged", () => {
    const out = formatTranscriptForClipboard([
      t("1", "hello", "x", 1, 5.9),
      t("2", "world", "x", 2, 125.3),
    ]);
    expect(out).toBe("[00:05] hello\n[02:05] world");
  });

  test("a row without audio_start_time falls back to its wall-clock timestamp", () => {
    expect(formatTranscriptForClipboard([t("1", "hi", "14:30:05", 1)])).toBe("14:30:05 hi");
  });

  test("an empty list gives an empty string", () => {
    expect(formatTranscriptForClipboard([])).toBe("");
  });

  test("channels interleave by start time, not input order", () => {
    const out = formatTranscriptForClipboard([
      sys(20, "c", { speaker: "SPEAKER_0" }),
      sys(12, "a", { speaker: "SPEAKER_0" }),
      mic(15, "b"),
    ]);
    expect(out).toBe("[00:12] Speaker 1: a\n[00:15] Me: b\n[00:20] Speaker 1: c");
  });

  test("consecutive rows of one confirmed speaker merge into one turn", () => {
    const anna = { speaker_label: "Anna", speaker_matched_by: "user" };
    const out = formatTranscriptForClipboard([
      sys(31, "one", anna), sys(34, "two", anna), sys(38, "three", anna),
    ]);
    expect(out).toBe("[00:31] Anna: one two three");
  });

  test("confirmed and auto-matched rows of the same name do not merge", () => {
    const out = formatTranscriptForClipboard([
      sys(1, "a", { speaker_label: "Anna", speaker_matched_by: "user" }),
      sys(2, "b", { speaker_label: "Anna", speaker_matched_by: "auto" }),
    ]);
    expect(out).toBe("[00:01] Anna: a\n[00:02] Anna (?): b");
  });

  test("an auto-matched name gets the (?) suffix", () => {
    expect(formatTranscriptForClipboard([sys(1, "hi", { speaker_label: "Boris", speaker_matched_by: "auto" })]))
      .toBe("[00:01] Boris (?): hi");
  });

  test("an unnamed microphone row is Me", () => {
    expect(formatTranscriptForClipboard([mic(1, "hi", { speaker: "MIC_SPEAKER_0" })])).toBe("[00:01] Me: hi");
  });

  test("a fallback row ignores its unconfirmed speaker_label", () => {
    expect(formatTranscriptForClipboard([mic(1, "hi", { speaker_label: "Speaker 1", speaker_matched_by: "fallback" })]))
      .toBe("[00:01] Me: hi");
  });

  test("two microphone clusters make unnamed microphone rows Me (?)", () => {
    const out = formatTranscriptForClipboard([
      mic(1, "a", { speaker: "MIC_SPEAKER_0" }),
      mic(2, "b", { speaker: "MIC_SPEAKER_1" }),
    ]);
    expect(out).toBe("[00:01] Me (?): a b");
  });

  test("an unnamed system row uses its cluster label", () => {
    expect(formatTranscriptForClipboard([sys(1, "hi", { speaker: "SPEAKER_1" })])).toBe("[00:01] Speaker 2: hi");
  });

  test("a system row without diarization is Others", () => {
    expect(formatTranscriptForClipboard([sys(1, "a"), sys(2, "b", { speaker: "SystemAudio" })]))
      .toBe("[00:01] Others: a b");
  });

  test("a confirmed microphone name gets the [mic] marker", () => {
    expect(formatTranscriptForClipboard([mic(1, "hi", { speaker_label: "Vasiliy", speaker_matched_by: "user" })]))
      .toBe("[00:01] Vasiliy [mic]: hi");
  });

  test("an auto-matched microphone name gets (?) then [mic]", () => {
    expect(formatTranscriptForClipboard([mic(1, "hi", { speaker_label: "Anna", speaker_matched_by: "auto" })]))
      .toBe("[00:01] Anna (?) [mic]: hi");
  });

  test("the same confirmed name on system then microphone does not merge", () => {
    const anna = { speaker_label: "Anna", speaker_matched_by: "user" };
    expect(formatTranscriptForClipboard([sys(1, "a", anna), mic(2, "b", anna)]))
      .toBe("[00:01] Anna: a\n[00:02] Anna [mic]: b");
  });

  test("a legacy row with a confirmed name keeps the name", () => {
    expect(formatTranscriptForClipboard([row(1, "hi", { speaker_label: "Anna", speaker_matched_by: "user" })]))
      .toBe("[00:01] Anna: hi");
  });
});

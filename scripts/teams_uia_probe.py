# /// script
# requires-python = ">=3.10"
# dependencies = ["comtypes>=1.4"]
# ///
"""Teams UI Automation probe: what Meetily's Teams observer would see.

Run on the machine to test, while a Teams call is open (windows may be
minimised):

    uv run teams_uia_probe.py              # 120 s
    uv run teams_uia_probe.py --seconds 300

It writes teams_uia_probe_<time>.txt next to itself. The file includes:
- the top-level Teams windows;
- every menu item in them with its full accessibility name, the texts inside
  it, and how Meetily reads it;
- the speaking-indicator changes per tile;
- a summary.

The file contains participant names; it stays on this machine unless you send it.
Ctrl+C stops early and still writes the summary.
"""

import argparse
import ctypes
import datetime
import locale
import platform
import sys
import time
from pathlib import Path

import comtypes
import comtypes.client

comtypes.client.GetModule("UIAutomationCore.dll")
from comtypes.gen import UIAutomationClient as UIA  # noqa: E402

NAME, CLASS, CTRL_TYPE, HWND = 30005, 30012, 30003, 30020
MENU_ITEM, TEXT = 50011, 50020
MATCH_SUBSTRING = 2
TEAMS_WINDOW_CLASS = "TeamsWebView"
SPEAKING_CLASS = "vdi-frame-occlusion"

# Mirrors frontend/src-tauri/src/audio/meeting_ui/teams/names.rs.
SELF_MARKERS = ["myself video", "моё видео", "мое видео"]
MUTED_MARKERS = ["muted", "уведомления отключены"]
DESCRIPTORS = ["unmuted", "video is on", "has control of production tools", "видео включено", "управляет рабочими инструментами"]
SUFFIXES = [" External unfamiliar", " External", " (Guest)", "(Guest)", " Внешний незнакомый", " Внешний", " (Гость)", "(Гость)"]


def is_tile(part: str) -> bool:
    lower = part.lower()
    return "context menu" in lower or "контекстн" in lower


class Context:
    """Tiles and descriptions learned from all menu items of one window (names.rs TileContext)."""

    def __init__(self, names):
        def lower_parts(n):
            return [p.strip().lower() for p in n.split(",")]

        tails = {}
        for parts in (lower_parts(n) for n in names):
            if len(parts) >= 2:
                tails[parts[-1]] = tails.get(parts[-1], 0) + 1
        self.tails = {t for t, c in tails.items() if c >= 2}
        shared = {}
        for n in names:
            if self.is_tile(n):
                for part in set(lower_parts(n)[1:]):
                    shared[part] = shared.get(part, 0) + 1
        self.shared = {t for t, c in shared.items() if c >= 2}

    def is_tile(self, raw):
        return is_tile(raw) or ("," in raw and raw.split(",")[-1].strip().lower() in self.tails)

    def is_descriptor(self, part):
        lower = part.lower()
        return lower in MUTED_MARKERS or lower in DESCRIPTORS or is_tile(part) or lower in self.shared


def normalize(name: str) -> str:
    name = " ".join(name.split())
    for suffix in SUFFIXES:
        if name.endswith(suffix):
            name = name[: -len(suffix)].rstrip()
    halves = [h.strip() for h in name.split(",")]
    return f"{halves[1]} {halves[0]}" if len(halves) == 2 and all(halves) else name


def meetily_reads(raw: str, ctx: "Context") -> str:
    if not ctx.is_tile(raw):
        return "NOT a tile"
    parts = [p.strip() for p in raw.split(",")]
    is_self = len(parts) > 1 and parts[0].lower() in SELF_MARKERS
    rest = parts[1:] if is_self else parts
    name_parts = rest[:2] if len(rest) >= 3 and not ctx.is_descriptor(rest[1]) else rest[:1]
    muted = any(p.lower() in MUTED_MARKERS for p in parts[1:])
    return f"tile '{normalize(', '.join(name_parts))}'" + (" (you)" if is_self else "") + (" (muted)" if muted else " (unmuted)")


class Log:
    def __init__(self, path: Path):
        self.f = path.open("w", encoding="utf-8")
        self.t0 = time.monotonic()

    def __call__(self, line: str = ""):
        # Wall clock too, to line the log up with a Meetily recording of the same call.
        stamp = f"{datetime.datetime.now():%H:%M:%S} {time.monotonic() - self.t0:7.1f}s "
        print(stamp + line, flush=True)
        self.f.write(stamp + line + "\n")
        self.f.flush()


def create_uia(log):
    for attempt in range(1, 11):
        try:
            uia = comtypes.client.CreateObject(UIA.CUIAutomation, interface=UIA.IUIAutomation)
            if attempt > 1:
                log(f"UI Automation created on attempt {attempt}")
            return uia
        except Exception as e:  # noqa: BLE001
            log(f"UI Automation creation failed (attempt {attempt}): {e!r}")
            time.sleep(1)
    raise SystemExit("UI Automation could not be created")


def all_of(arr):
    return [arr.GetElement(i) for i in range(arr.Length)] if arr else []


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=120)
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

    out = Path(__file__).with_name(f"teams_uia_probe_{datetime.datetime.now():%Y%m%d_%H%M%S}.txt")
    log = Log(out)
    ui_lang = ctypes.windll.kernel32.GetUserDefaultUILanguage()
    log(f"Windows {platform.version()} {platform.release()}, UI language id 0x{ui_lang:04x}, locale {locale.getlocale()}")
    uia = create_uia(log)  # comtypes initialises COM on import

    menu_items = uia.CreatePropertyCondition(CTRL_TYPE, MENU_ITEM)
    texts = uia.CreatePropertyCondition(CTRL_TYPE, TEXT)
    speaking = uia.CreatePropertyConditionEx(CLASS, SPEAKING_CLASS, MATCH_SUBSTRING)
    raw_cache = uia.CreateCacheRequest()
    raw_cache.AddProperty(CLASS)
    raw_cache.TreeFilter = uia.RawViewCondition
    raw_cache.AutomationElementMode = 0  # none: existence is enough
    # Live elements in the raw view, to walk up from a speaking element.
    raw_live = uia.CreateCacheRequest()
    raw_live.AddProperty(CLASS)
    raw_live.TreeFilter = uia.RawViewCondition
    walker = uia.RawViewWalker
    anything = uia.CreateTrueCondition()

    # Windows whose menu items Meetily reads no tile from (a 1:1 call):
    # watched as a whole, since the speaking indicator may sit outside them.
    unread: list = []
    where_now: dict[str, frozenset] = {}
    tokens_now: dict[str, set] = {}
    seen_raw: dict[str, str] = {}
    speaking_now: dict[str, bool] = {}
    speaking_ticks: dict[str, int] = {}
    tiles: list = []
    last_scan = -1e9
    errors = 0
    end = time.monotonic() + args.seconds

    def ancestors(el, depth=8):
        out = []
        for _ in range(depth):
            el = walker.GetParentElement(el)
            if not el:
                break
            out.append(f"{el.CurrentLocalizedControlType}:{(el.CurrentName or '')[:50]!r}")
        return " < ".join(out)

    def watch_unread():
        """Log where speaking-class elements are, and every class token that
        appears or disappears anywhere in the window."""
        nonlocal errors
        for w, wname in unread:
            try:
                t = time.monotonic()
                found = all_of(w.FindAllBuildCache(UIA.TreeScope_Descendants, speaking, raw_live))
                where = frozenset(ancestors(e) for e in found)
                if where != where_now.get(wname):
                    where_now[wname] = where
                    log(f"[{wname}] {len(found)} '{SPEAKING_CLASS}' element(s)")
                    for chain in sorted(where):
                        log(f"    in {chain}")
                els = all_of(w.FindAllBuildCache(UIA.TreeScope_Descendants, anything, raw_cache))
                tokens = {tok for e in els for tok in (e.CachedClassName or "").split()}
                if wname not in tokens_now:
                    log(f"[{wname}] {len(els)} raw element(s), {len(tokens)} class token(s), {1000 * (time.monotonic() - t):.0f} ms")
                else:
                    added, gone = sorted(tokens - tokens_now[wname]), sorted(tokens_now[wname] - tokens)
                    if added or gone:
                        log(f"[{wname}] classes +{added[:20]} -{gone[:20]}")
                tokens_now[wname] = tokens
            except Exception as e:  # noqa: BLE001
                errors += 1
                log(f"[{wname}] watch failed: {e!r}")

    def scan():
        nonlocal tiles, errors, unread
        unread = []
        root = uia.GetRootElement()
        windows = all_of(root.FindAll(UIA.TreeScope_Children, uia.CreateTrueCondition()))
        teams = []
        for w in windows:
            try:
                cls, name = w.CurrentClassName or "", w.CurrentName or ""
            except Exception:  # noqa: BLE001
                continue
            if cls == TEAMS_WINDOW_CLASS:
                teams.append((w, name))
            elif "Teams" in name:
                log(f"  other Teams-titled window: class={cls!r} name={name!r}")
        log(f"scan: {len(teams)} {TEAMS_WINDOW_CLASS} window(s): " + " | ".join(repr(n) for _, n in teams))
        found = []
        for w, wname in teams:
            try:
                items = all_of(w.FindAll(UIA.TreeScope_Descendants, menu_items))
            except Exception as e:  # noqa: BLE001
                errors += 1
                log(f"  menu item search failed in {wname!r}: {e!r}")
                continue
            log(f"  window {wname!r}: {len(items)} menu item(s)")
            named = []
            for el in items:
                try:
                    named.append((el.CurrentName or "", el))
                except Exception:  # noqa: BLE001
                    continue
            ctx = Context([raw for raw, _ in named])
            # "System" alone is the main window without a call.
            if not any(ctx.is_tile(raw) for raw, _ in named) and any(raw not in ("", "System") for raw, _ in named):
                unread.append((w, wname))
                log(f"  window {wname!r}: no tile Meetily can read, watching the whole window")
            for raw, el in named:
                if raw not in seen_raw:
                    try:
                        inner = [t.CurrentName for t in all_of(el.FindAll(UIA.TreeScope_Subtree, texts)) if t.CurrentName]
                    except Exception:  # noqa: BLE001
                        inner = []
                    seen_raw[raw] = meetily_reads(raw, ctx)
                    log(f"    menu item {raw!r}")
                    log(f"      texts inside: {inner}")
                    log(f"      Meetily reads: {seen_raw[raw]}")
                found.append((raw, el))
        tiles = found

    try:
        while time.monotonic() < end:
            if time.monotonic() - last_scan >= 10:
                last_scan = time.monotonic()
                try:
                    scan()
                except Exception as e:  # noqa: BLE001
                    errors += 1
                    log(f"scan failed: {e!r}")
            for raw, el in tiles:
                try:
                    on = el.FindAllBuildCache(UIA.TreeScope_Descendants, speaking, raw_cache).Length > 0
                except Exception:  # noqa: BLE001
                    errors += 1
                    continue
                if on:
                    speaking_ticks[raw] = speaking_ticks.get(raw, 0) + 1
                if on != speaking_now.get(raw, False):
                    speaking_now[raw] = on
                    log(f"{'SPEAKING' if on else 'stopped '}: {raw!r}")
            watch_unread()
            time.sleep(0.5)
    except KeyboardInterrupt:
        log("stopped by Ctrl+C")

    log()
    log("=== summary ===")
    log(f"distinct menu items: {len(seen_raw)}, read as tiles by Meetily: {sum(1 for v in seen_raw.values() if v != 'NOT a tile')}")
    for raw, reading in seen_raw.items():
        log(f"  {reading:40} <- {raw!r}  speaking ticks: {speaking_ticks.get(raw, 0)}")
    log(f"errors: {errors}")
    log(f"written to {out}")


if __name__ == "__main__":
    main()

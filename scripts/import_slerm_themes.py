#!/usr/bin/env python3
"""Turns slerm's themes into mms themes.

slerm (a terminal) carries the Helix themes as a few base colours each: background, foreground,
accent, chrome, selection and the 16 ANSI colours. mms needs a full palette, so this derives each
of its colours from those, the same way mms's own Dark theme follows slerm's default colours.

    scripts/import_slerm_themes.py ~/src/slerm

writes themes/<name>.toml for every slerm theme and copies slerm's theme licenses next to them.
"""

import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "themes"
FIELDS = ["background", "foreground", "selection_bg", "accent", "border"]
BLACK = (0, 0, 0)


def rgb(value):
    return ((value >> 16) & 255, (value >> 8) & 255, value & 255)


def mix(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def hex_color(c):
    return "#%02x%02x%02x" % c


def palette(t):
    """mms's colours, in its palette's order, from a slerm theme `t`.

    Surfaces come from the background stepped toward the foreground, not from slerm's chrome
    colours: those are a terminal's tab bar, which some light themes make dark. For slerm's
    default colours the steps land on mms's Dark theme.
    """
    bg, fg, ansi = t["background"], t["foreground"], t["ansi"]
    toward = lambda amount: mix(bg, fg, amount)
    # Recessed areas and lines go darker; less so on a light background.
    shade = 1.0 if t["dark"] else 0.5
    return [
        ("bg", bg),
        ("panel", toward(0.04)),
        ("panel_dark", toward(0.02)),
        ("header", toward(0.10)),
        ("hover", toward(0.15)),
        ("row", toward(0.025)),
        ("row_alt", toward(0.01)),
        ("scale_row", mix(bg, t["selection_bg"], 0.6)),
        ("scale_out", mix(bg, BLACK, 0.13 * shade)),
        ("scale_root", mix(bg, t["accent"], 0.23)),
        ("row_selected", mix(bg, t["selection_bg"], 0.65)),
        ("lane", mix(bg, BLACK, 0.08 * shade)),
        ("grid_bar", toward(0.18)),
        ("grid_beat", toward(0.095)),
        ("grid_sub", toward(0.05)),
        ("separator", mix(bg, BLACK, 0.3 * shade)),
        ("border", t["border"]),
        ("text", fg),
        ("text_dim", mix(fg, bg, 0.4)),
        ("accent", t["accent"]),
        ("selection", t["selection_bg"]),
        ("select", fg),
        ("playhead", fg),
        ("loop_range", toward(0.3)),
        ("clip_loop", ansi[3]),
        ("mute", ansi[3]),
        ("solo", ansi[12]),
        ("arm", ansi[1]),
        ("live", ansi[2]),
        ("violet", ansi[13]),
        ("wave_low", ansi[1]),
        ("wave_mid", ansi[3]),
        ("wave_high", ansi[12]),
        ("wave_quiet", mix(bg, ansi[14], 0.45)),
        ("wave_loud", mix(ansi[14], fg, 0.6)),
    ]


def title(name):
    return " ".join(w[:1].upper() + w[1:] for w in re.split(r"[-_ ]+", name) if w)


def themes(source):
    entry = re.compile(r'\(\s*"([^"]+)",\s*Theme\s*\{(.*?)\},\s*\)', re.S)
    for name, body in entry.findall(source):
        t = {"dark": re.search(r"dark:\s*(true|false)", body).group(1) == "true"}
        for field in FIELDS:
            t[field] = rgb(int(re.search(rf"\b{field}:\s*0x([0-9a-fA-F]+)", body).group(1), 16))
        ansi = re.search(r"ansi:\s*\[(.*?)\]", body, re.S).group(1)
        t["ansi"] = [rgb(int(v, 16)) for v in re.findall(r"0x([0-9a-fA-F]+)", ansi)]
        yield name, t


def main():
    slerm = Path(sys.argv[1] if len(sys.argv) > 1 else "~/src/slerm").expanduser()
    licenses = slerm / "themes" / "LICENSES"
    shutil.copytree(licenses, OUT / "LICENSES", dirs_exist_ok=True)
    licensed = {p.stem.lower(): p.name for p in licenses.iterdir()}
    count = 0
    for name, t in themes((slerm / "src" / "themes.rs").read_text()):
        source = f'Helix\'s "{name}" theme, by way of slerm.'
        if name.lower() in licensed:
            source += f" Its license is LICENSES/{licensed[name.lower()]}."
        lines = [f"# {source}", f'name = "{title(name)}"', f"dark = {'true' if t['dark'] else 'false'}", "", "[colors]"]
        lines += [f'{key} = "{hex_color(c)}"' for key, c in palette(t)]
        (OUT / f"{name}.toml").write_text("\n".join(lines) + "\n")
        count += 1
    print(f"wrote {count} themes to {OUT}")


if __name__ == "__main__":
    main()

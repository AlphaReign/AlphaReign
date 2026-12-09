#!/usr/bin/env python3
"""Writes src/color-schemes.css: one light and one dark colour scheme for each Tailwind colour.

Run from the web folder after a Tailwind update:  python3 scripts/make-color-schemes.py
The values are read from Tailwind's own theme file, so the schemes use the exact Tailwind colours.
"""
import re
from pathlib import Path

ACCENTS = ["red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue",
           "indigo", "violet", "purple", "fuchsia", "pink", "rose"]
NEUTRALS = ["slate", "gray", "zinc", "neutral", "stone", "taupe", "mauve", "mist", "olive"]
# Bright colours on which white text is hard to read: their buttons get dark text.
BRIGHT = {"amber", "yellow", "lime"}

theme = Path("node_modules/tailwindcss/theme.css").read_text()
shade = {(name, int(step)): value for name, step, value in re.findall(r"--color-([a-z]+)-(\d+):\s*([^;]+);", theme)}


def mix(colour: str, percent: int, base: str) -> str:
    return f"color-mix(in oklab, {colour} {percent}%, {base})"


def scheme(name: str) -> str:
    c = lambda step: shade[(name, step)]
    neutral = name in NEUTRALS
    white, black = "oklch(1 0 0)", "oklch(0.13 0 0)"
    # Text keeps a neutral tone in the colourful schemes, so long reading stays easy.
    ink, paper = (c(950), c(50)) if neutral else ("oklch(0.145 0 0)", "oklch(0.985 0 0)")
    if neutral:
        light_primary, light_on = c(900), c(50)
        dark_primary, dark_on = c(200), c(900)
        tint = 100  # the whole surface takes the neutral's own tone
    else:
        light_primary, light_on = (c(400), c(950)) if name in BRIGHT else (c(600), white)
        dark_primary, dark_on = c(400), c(950)
        tint = 100
    light = {
        "background": mix(c(50), 35 if not neutral else 60, white),
        "foreground": ink,
        "card": white,
        "card-foreground": ink,
        "popover": white,
        "popover-foreground": ink,
        "primary": light_primary,
        "primary-foreground": light_on,
        "secondary": mix(c(100), tint, white),
        "secondary-foreground": c(900),
        "muted": mix(c(100), 70, white),
        "muted-foreground": mix(c(600), 60, "oklch(0.45 0 0)"),
        "accent": c(100),
        "accent-foreground": c(900),
        "border": mix(c(300), 45, "oklch(0.9 0 0)"),
        "input": mix(c(300), 60, "oklch(0.87 0 0)"),
        "ring": c(500),
        "sidebar": mix(c(50), 70, white),
        "sidebar-foreground": ink,
        "sidebar-primary": light_primary,
        "sidebar-primary-foreground": light_on,
        "sidebar-accent": c(100),
        "sidebar-accent-foreground": c(900),
        "sidebar-border": mix(c(300), 45, "oklch(0.9 0 0)"),
        "sidebar-ring": c(500),
        "ar-grad-1": c(600),
        "ar-grad-2": c(400),
    }
    deep = c(950)
    dark = {
        "background": mix(deep, 22 if not neutral else 100, black),
        "foreground": paper,
        "card": mix(c(900), 30 if not neutral else 55, "oklch(0.18 0 0)"),
        "card-foreground": paper,
        "popover": mix(c(900), 35 if not neutral else 60, "oklch(0.19 0 0)"),
        "popover-foreground": paper,
        "primary": dark_primary,
        "primary-foreground": dark_on,
        "secondary": mix(c(800), 30 if not neutral else 70, "oklch(0.24 0 0)"),
        "secondary-foreground": c(50),
        "muted": mix(c(800), 25 if not neutral else 60, "oklch(0.22 0 0)"),
        "muted-foreground": mix(c(300), 35 if not neutral else 80, "oklch(0.7 0 0)"),
        "accent": mix(c(700), 30 if not neutral else 60, "oklch(0.25 0 0)"),
        "accent-foreground": c(50),
        "border": "oklch(1 0 0 / 10%)",
        "input": "oklch(1 0 0 / 15%)",
        "ring": dark_primary,
        # The side bar is a step lighter than the page, so the page sits in it like a sheet.
        "sidebar": c(900) if neutral else mix(c(900), 30, "oklch(0.205 0 0)"),
        "sidebar-foreground": paper,
        "sidebar-primary": dark_primary,
        "sidebar-primary-foreground": dark_on,
        "sidebar-accent": mix(c(700), 30 if not neutral else 60, "oklch(0.28 0 0)"),
        "sidebar-accent-foreground": c(50),
        "sidebar-border": "oklch(1 0 0 / 10%)",
        "sidebar-ring": dark_primary,
        "ar-grad-1": c(400),
        "ar-grad-2": c(200),
    }
    block = lambda selector, tokens: selector + " {\n" + "".join(f"  --{k}: {v};\n" for k, v in tokens.items()) + "}\n"
    return block(f':root[data-color="{name}"]', light) + block(f':root[data-color="{name}"].dark', dark)


out = ["/* Made by scripts/make-color-schemes.py from Tailwind's colours. Do not change by hand. */\n"]
for name in ACCENTS + NEUTRALS:
    out.append(scheme(name))
Path("src/color-schemes.css").write_text("\n".join(out))

names = ACCENTS + NEUTRALS
swatches = ",\n".join(f"  {{ name: '{n}', label: '{n.capitalize()}', swatch: '{shade[(n, 500)]}' }}" for n in names)
Path("src/lib/color-schemes.ts").write_text(
    "// Made by scripts/make-color-schemes.py. Do not change by hand.\n"
    f"export const COLOR_SCHEMES = [\n{swatches},\n] as const\n\n"
    "export type ColorScheme = (typeof COLOR_SCHEMES)[number]['name']\n"
)
print(len(names), "schemes written")

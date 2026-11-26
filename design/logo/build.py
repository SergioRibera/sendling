"""Build the Sendling logo kit masters.

Run from this directory with a Python that has fontTools and uharfbuzz:

    nix shell --impure --expr 'with import <nixpkgs> {}; python3.withPackages (p: [p.fonttools p.uharfbuzz])' \
        -c python3 build.py

The symbol is two hooks of the same ring, the second the first rotated 180°
about the centre: the upper one (sender) hands over to the lower one
(receiver) across the gap, and together they read as an "s".
"""

import math
from pathlib import Path

OUT = Path(__file__).parent / "kit"
FONT = Path(__file__).parent / "fonts" / "Figtree.ttf"

# Palette (see guidelines.md).
EMBER = "#F2552C"  # sender hook, brand colour
INK = "#16171C"    # receiver hook, text
PAPER = "#FFFFFF"

C = 128.0  # canvas centre


def hook(cx, cy, r, w, start, end):
    """Filled outline of an arc stroke with round caps, travelling
    counter-clockwise (visually) from `start` to `end` degrees."""
    ro, ri, cap = r + w / 2, r - w / 2, w / 2

    def pt(radius, deg):
        a = math.radians(deg)
        return cx + radius * math.cos(a), cy - radius * math.sin(a)

    sweep = (end - start) % 360
    large = 1 if sweep > 180 else 0
    os_, oe = pt(ro, start), pt(ro, end)
    is_, ie = pt(ri, start), pt(ri, end)
    f = lambda p: f"{p[0]:.2f} {p[1]:.2f}"
    return (
        f"M{f(os_)} A{ro:g} {ro:g} 0 {large} 0 {f(oe)} "
        f"A{cap:g} {cap:g} 0 0 0 {f(ie)} "
        f"A{ri:g} {ri:g} 0 {large} 1 {f(is_)} "
        f"A{cap:g} {cap:g} 0 0 0 {f(os_)} Z"
    )


def rotate180(d):
    """Rotate a path made of absolute M/L/A/Z commands 180° about the centre."""
    spaced = d.replace("M", "M ").replace("L", "L ").replace("A", "A ").replace("Z", " Z")
    out, tokens = [], spaced.split()
    i = 0
    while i < len(tokens):
        t = tokens[i]
        if t in ("M", "L"):
            x, y = float(tokens[i + 1]), float(tokens[i + 2])
            out.append(f"{t}{2*C - x:.2f} {2*C - y:.2f}")
            i += 3
        elif t == "A":
            rx, ry, rot, la, sw, x, y = tokens[i + 1 : i + 8]
            out.append(f"A{rx} {ry} {rot} {la} {sw} {2*C - float(x):.2f} {2*C - float(y):.2f}")
            i += 8
        elif t == "Z":
            out.append("Z")
            i += 1
        else:
            raise ValueError(t)
    return " ".join(out)


def symbol_paths(r, w, d, start=30):
    """The two hooks: upper centred left-up, lower centred right-down."""
    upper = hook(C - d, C - r, r, w, start, 270)
    return upper, rotate180(upper)


# Master: ring radius 44, stroke 29, hooks offset 22 either side.
MASTER = symbol_paths(r=44, w=29, d=22)
# Small sizes (≤ 32 px): heavier stroke, wider handover gap so it stays open.
SMALL = symbol_paths(r=42, w=34, d=31)


def svg(view_box, body, title):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}">\n'
        f"  <title>{title}</title>\n{body}</svg>\n"
    )


def symbol_body(paths, upper=INK, lower=INK, indent="  "):
    u, l = paths
    if upper == lower:
        return f'{indent}<path fill="{upper}" d="{u} {l}"/>\n'
    return f'{indent}<path fill="{upper}" d="{u}"/>\n{indent}<path fill="{lower}" d="{l}"/>\n'


# --- wordmark -------------------------------------------------------------

def wordmark_paths(text="sendling", weight=650, size=150.0, tracking=-0.012):
    """Outlined `text` in Figtree at `weight`, baseline at y=0, x from 0.
    Returns (path data, advance width, x-height, ascender, descender) in
    output units."""
    import uharfbuzz as hb
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.ttLib import TTFont

    font = TTFont(FONT)
    upem = font["head"].unitsPerEm
    scale = size / upem
    glyphs = font.getGlyphSet(location={"wght": weight})

    blob = hb.Blob.from_file_path(str(FONT))
    hb_font = hb.Font(hb.Face(blob))
    hb_font.set_variations({"wght": weight})
    buf = hb.Buffer()
    buf.add_str(text)
    buf.guess_segment_properties()
    hb.shape(hb_font, buf, {"kern": True, "liga": True})

    order = font.getGlyphOrder()
    pen = SVGPathPen(glyphs)
    x = 0.0
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        name = order[info.codepoint]
        t = TransformPen(pen, (scale, 0, 0, -scale, x + pos.x_offset * scale, -pos.y_offset * scale))
        glyphs[name].draw(t)
        x += pos.x_advance * scale + tracking * size
    x -= tracking * size
    os2 = font["OS/2"]
    return pen.getCommands(), x, os2.sxHeight * scale, os2.sTypoAscender * scale, os2.sTypoDescender * scale


def lockups():
    word, width, xh, asc, desc = wordmark_paths()
    files = {}

    # Horizontal: symbol 256 high; wordmark x-height centred on the symbol
    # centre, nudged up 2 % (optical centre), gap = 2 stroke widths.
    gap = 2 * 29
    sym_right = C + 22 + 44 + 29 / 2  # right edge of the lower hook
    sym_left = C - 22 - 44 - 29 / 2
    baseline = C + xh / 2 - 0.02 * 256
    tx = sym_right + gap
    total_w = tx + width - sym_left
    vb = f"{sym_left - 24:.1f} 0 {total_w + 48:.1f} 256"
    for name, upper, lower, text in [
        ("horizontal", INK, INK, INK),
        ("horizontal-color", EMBER, INK, INK),
        ("horizontal-reversed", EMBER, PAPER, PAPER),
    ]:
        body = symbol_body(MASTER, upper, lower)
        body += f'  <path fill="{text}" transform="translate({tx:.2f} {baseline:.2f})" d="{word}"/>\n'
        files[f"lockup-{name}.svg"] = svg(vb, body, "Sendling")

    # Stacked: symbol above at 1.5x, wordmark centred below, one stroke
    # width (scaled) between them.
    k = 1.5
    sym_h = (4 * 44 + 29) * k
    sym_top = C - (2 * 44 + 29 / 2) * k
    word_top = sym_top + sym_h + 29 * k
    wb = word_top + asc  # baseline
    total_h = wb - desc - sym_top
    w_all = max(width, (sym_right - sym_left) * k)
    vb = f"{C - w_all / 2 - 24:.1f} {sym_top - 24:.1f} {w_all + 48:.1f} {total_h + 48:.1f}"
    for name, upper, lower, text in [
        ("stacked", INK, INK, INK),
        ("stacked-color", EMBER, INK, INK),
        ("stacked-reversed", EMBER, PAPER, PAPER),
    ]:
        body = f'  <g transform="translate({C:.2f} {C:.2f}) scale({k}) translate({-C:.2f} {-C:.2f})">\n' + symbol_body(MASTER, upper, lower, "    ") + "  </g>\n"
        body += f'  <path fill="{text}" transform="translate({C - width / 2:.2f} {wb:.2f})" d="{word}"/>\n'
        files[f"lockup-{name}.svg"] = svg(vb, body, "Sendling")

    # Wordmark alone.
    vb = f"-8 {-asc - 8:.1f} {width + 16:.1f} {asc - desc + 16:.1f}"
    files["wordmark.svg"] = svg(vb, f'  <path fill="{INK}" d="{word}"/>\n', "Sendling")
    files["wordmark-reversed.svg"] = svg(vb, f'  <path fill="{PAPER}" d="{word}"/>\n', "Sendling")
    return files


def app_icon(tile, upper, lower, scale=0.62, radius=58):
    """Rounded-square app icon: the master symbol at `scale` on a `tile`,
    nudged up 1.5 % for the optical centre."""
    body = f'  <rect width="256" height="256" rx="{radius}" fill="{tile}"/>\n'
    body += (
        f'  <g transform="translate({C} {C - 0.015 * 256:.2f}) scale({scale}) translate({-C} {-C})">\n'
        + symbol_body(MASTER, upper, lower, "    ")
        + "  </g>\n"
    )
    return svg("0 0 256 256", body, "Sendling")


def main():
    OUT.mkdir(exist_ok=True)
    files = {
        "symbol.svg": svg("0 0 256 256", symbol_body(MASTER), "Sendling"),
        "symbol-color.svg": svg("0 0 256 256", symbol_body(MASTER, EMBER, INK), "Sendling"),
        "symbol-reversed.svg": svg("0 0 256 256", symbol_body(MASTER, EMBER, PAPER), "Sendling"),
        "symbol-small.svg": svg("0 0 256 256", symbol_body(SMALL), "Sendling"),
        "symbol-small-color.svg": svg("0 0 256 256", symbol_body(SMALL, EMBER, INK), "Sendling"),
        "symbol-small-reversed.svg": svg("0 0 256 256", symbol_body(SMALL, EMBER, PAPER), "Sendling"),
        "app-icon.svg": app_icon(INK, EMBER, PAPER),
        "app-icon-light.svg": app_icon(PAPER, EMBER, INK),
        # Square tiles for platforms that mask the icon themselves; the
        # maskable one keeps the mark inside the 80 % safe zone.
        "web-tile.svg": app_icon(INK, EMBER, PAPER, scale=0.62, radius=0),
        "web-tile-maskable.svg": app_icon(INK, EMBER, PAPER, scale=0.5, radius=0),
    }
    files.update(lockups())
    for name, content in files.items():
        (OUT / name).write_text(content)
        print("wrote", OUT / name)


if __name__ == "__main__":
    main()

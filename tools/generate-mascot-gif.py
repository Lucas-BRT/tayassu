#!/usr/bin/env python3
"""Render docs/assets/armadillos.gif: armadillos walking through a forest.

The title, "Toly", is the planned new name of the project. The picture is a preview of the mascot planned for the future terminal interface. It is drawn
as terminal quadrant cells: each cell holds 2 x 2 sub-pixels and at most two
colours, and keeps a width/height ratio close to a terminal cell (about 0.42).

Requires Python 3 (standard library only) and ffmpeg on PATH.
Usage: tools/generate-mascot-gif.py [OUTPUT.gif]
"""

import collections
import pathlib
import random
import subprocess
import sys

OUTPUT = pathlib.Path(__file__).resolve().parent.parent / "docs/assets/armadillos.gif"

# One sub-pixel in output pixels; a cell is therefore 10 x 24 (ratio 0.417).
SUB_W, SUB_H = 5, 12
# Canvas in sub-pixels: a title band above the forest scene, 80 cells wide.
# Scene rows are counted from the bottom of the title band.
TITLE_HEIGHT, SCENE_HEIGHT = 11, 26
WIDTH, HEIGHT = 160, TITLE_HEIGHT + SCENE_HEIGHT
# Rows by which the tree crowns may rise into the title band, below the lettering.
CROWN_RISE = 2
FPS = 10
# One loop. Every scenery period and the gait period divide their own shift over it.
FRAMES = 160
GAIT = 8
# Frames per one sub-pixel of scroll; the ground matches the speed of a planted foot.
FAR_STEP, MID_STEP, GROUND_STEP = 4, 2, 1
GROUND_Y = 22
SEED = 62

BACKGROUND = "#171c16"
INK = "#e8e2cc"
OCHRE = "#e0ac4a"
LEAF = "#8fb573"


# Title lettering: one font pixel is two sub-pixels wide and one tall, which is
# nearly square on screen. Rows 6 and 7 are for descenders.
TITLE_GLYPHS = (
    ("#####", "..#..", "..#..", "..#..", "..#..", "..#..", ".....", "....."),
    ("....", "....", ".##.", "#..#", "#..#", ".##.", "....", "...."),
    ("#.", "#.", "#.", "#.", "#.", ".#", "..", ".."),
    ("....", "....", "#..#", "#..#", "#..#", ".###", "...#", ".##."),
)
FONT_PIXEL_WIDTH = 2
GLYPH_GAP = 1
TITLE_TOP = 1


def mix(first, second, amount):
    """Blend two #rrggbb colours; amount 0 keeps the first one."""
    return "#" + "".join(
        f"{round(int(first[i:i + 2], 16) * (1 - amount) + int(second[i:i + 2], 16) * amount):02x}"
        for i in (1, 3, 5)
    )


# Sprite keys: A shell, H lit plates, G grooves, K legs, F face skin, C claws,
# O eye, P nose, E ear, D far-side leg, '.' clear.
COAT = dict(A="#a8825c", H="#d9b98e", G="#4a3222", K="#6e5446", F="#96775f",
            P="#c08a7c", C="#ead9bd", O="#140c08", E="#8a6650")
TINTS = ("#3fae94", "#5a8be8", "#a47ad6")


def with_far_leg(coat):
    return dict(coat, D=mix(coat["K"], BACKGROUND, 0.40))


def tint(base):
    return with_far_leg(dict(COAT, A=base, H=mix(base, "#ffffff", 0.38),
                             G=mix(base, "#000000", 0.55)))


def art(text):
    rows = [row.strip() for row in text.strip().split("\n")]
    assert len(rows) == 8 and len({len(row) for row in rows}) == 1
    return [list(row) for row in rows]


# Approved quadrant sprites, 17 x 4 and 11 x 4 cells, facing left.
BIG = art("""
..............HHHHHHHHHHHH........
..........HHHHAAGAAGAAGAHHHH......
......EE..HHAAAAGAAGAAGAAAAAAA....
......EEHHHHAAAAGAAGAAGAAAAAAAAA..
....HHHHFFHHAAAAGAAGAAGAAAAAAAAA..
..HHOOFFFFKKAAAAAAAAAAAAAAAAAAAAKK
PPFFFF....KKKK..........KKKK....KK
........CCCC............KKKKKK....
""")
SMALL = art("""
......................
......................
..........HHHHHH......
....EE..HHAAGAGAHH....
....EEHHHHAAGAGAAAAA..
..HHOOFFAAAAAAAAAAAAKK
PPFFFF..KKKK....KKKK..
......CCCC......KKKK..
""")


def tidy(grid):
    """Where a lit rim would share a cell with a groove and shell, use the shell colour."""
    for y in range(0, 8, 2):
        for x in range(0, len(grid[0]), 2):
            block = [(x + i, y + j) for i in (0, 1) for j in (0, 1)]
            if {"H", "G", "A"} <= {grid[by][bx] for bx, by in block}:
                for bx, by in block:
                    if grid[by][bx] == "H":
                        grid[by][bx] = "A"


for _row in (2, 3, 4):  # fourth groove of the large sprite
    BIG[_row][13] = "G"
tidy(BIG)
tidy(SMALL)

# Gait: the foot offset per phase (negative is forward, the animal faces left).
# Phases 0-4 are planted and drift back one sub-pixel per frame, like the ground;
# phases 5-7 are lifted and swing forward.
STRIDE = (-2, -1, 0, 1, 2, 1, 0, -1)
LIFTED = range(5, GAIT)

# Per size: tail cells kept on the leg rows, head columns on row 6, and the legs
# as (hip x, hip width, foot x, foot width, foot colour, key, phase shift).
# The 'D' legs are the far side of the body and move in the opposite phase.
RIG = {
    "big": dict(
        keep=((32, 6), (33, 6)), head=6, nod=10,
        legs=(
            (15, 3, 14, 4, "D", "D", 4),
            (21, 3, 21, 4, "D", "D", 0),
            (10, 4, 8, 4, "C", "K", 0),
            (24, 4, 24, 6, "K", "K", 4),
        ),
    ),
    "small": dict(
        keep=(), head=6, nod=8,
        legs=(
            (11, 2, 10, 3, "D", "D", 4),
            (15, 2, 14, 3, "D", "D", 0),
            (8, 4, 6, 4, "C", "K", 0),
            (16, 4, 16, 4, "K", "K", 4),
        ),
    ),
}


def nod(grid, columns):
    """Lower the head by one sub-pixel row (the prototype's sniff); the shell stays put."""
    out = [row[:] for row in grid]
    for x in range(columns):
        column = [grid[y][x] for y in range(8)]
        for y in range(1, 8):
            lowered = column[y - 1]
            out[y][x] = lowered if lowered != "." else (column[y] if y == 7 else ".")
    return out


def walk(size, base, phase, sniffing):
    rig = RIG[size]
    width = len(base[0])
    grid = [row[:] for row in base]
    for y in (6, 7):
        for x in range(width):
            if (y == 6 and x < rig["head"]) or (x, y) in rig["keep"]:
                continue
            grid[y][x] = "."

    def paint(x, y, length, key):
        for column in range(x, x + length):
            if 0 <= column < width and grid[y][column] == ".":
                grid[y][column] = key

    # Near legs are painted first so they stay in front of the far ones.
    for hip_x, hip_w, foot_x, foot_w, foot_key, key, shift in reversed(rig["legs"]):
        step = (phase + shift) % GAIT
        offset = STRIDE[step]
        if step in LIFTED:
            # Only the upper row remains, so the foot clearly leaves the ground.
            paint(foot_x + offset + 1, 6, foot_w - 1, foot_key)
        else:
            paint(hip_x + int(offset / 2), 6, hip_w, key)
            paint(foot_x + offset, 7, foot_w, foot_key)
    return nod(grid, rig["nod"]) if sniffing else grid


# Colour priority when a cell holds more than two colours.
WEIGHT = dict(O=9, G=1.6, P=1.5, E=1.3, D=0.8)


def to_cells(grid, coat):
    """Reduce a sprite to at most two colours per 2 x 2 cell, as a terminal must."""
    rgb = {key: bytes.fromhex(value[1:]) for key, value in coat.items()}
    out = [["."] * len(grid[0]) for _ in range(8)]
    for cy in range(0, 8, 2):
        for cx in range(0, len(grid[0]), 2):
            spots = [(cx + i, cy + j) for j in (0, 1) for i in (0, 1)]
            subs = [grid[y][x] for x, y in spots]
            score = collections.Counter()
            for sub in subs:
                score[sub] += WEIGHT.get(sub, 1)
            keep = [key for key, _ in score.most_common(2)]
            for (x, y), sub in zip(spots, subs):
                if sub in keep:
                    out[y][x] = sub
                elif sub == ".":
                    out[y][x] = keep[0]
                else:
                    out[y][x] = min(
                        (key for key in keep if key != "."),
                        key=lambda key: sum((p - q) ** 2 for p, q in zip(rgb[sub], rgb[key])),
                    )
    return out


class Layer:
    """A horizontally periodic strip of scenery, drawn once and scrolled."""

    def __init__(self, period, step):
        assert (FRAMES // step) % period == 0, "layer would jump at the loop point"
        self.period, self.step = period, step
        self.pixels = {}

    def dot(self, x, y, colour):
        if -CROWN_RISE <= y < SCENE_HEIGHT:
            self.pixels[(x % self.period, y)] = colour

    def rect(self, x, y, w, h, colour):
        for i in range(w):
            for j in range(h):
                self.dot(x + i, y + j, colour)

    def blob(self, cx, cy, rx, ry, colour):
        for dx in range(-rx, rx + 1):
            for dy in range(-ry, ry + 1):
                if (dx / (rx + 0.3)) ** 2 + (dy / (ry + 0.3)) ** 2 <= 1:
                    self.dot(cx + dx, cy + dy, colour)

    def draw(self, frame, canvas):
        # The animals walk left, so the scenery drifts to the right.
        shift = frame // self.step
        for y in range(-CROWN_RISE, SCENE_HEIGHT):
            for x in range(WIDTH):
                colour = self.pixels.get(((x - shift) % self.period, y))
                if colour:
                    canvas[TITLE_HEIGHT + y][x] = colour


def far_forest(rng):
    layer = Layer(40, FAR_STEP)
    trunk = mix(BACKGROUND, LEAF, 0.10)
    crown = mix(BACKGROUND, LEAF, 0.14)
    for x in (4, 15, 23, 33):
        layer.rect(x, rng.randint(4, 7), 2, GROUND_Y, trunk)
    for x in range(0, 40, 5):
        layer.blob(x + rng.randint(0, 2), rng.randint(1, 4), rng.randint(4, 6), 2, crown)
    for x in range(0, 40, 4):
        layer.blob(x, GROUND_Y - 1, rng.randint(3, 4), rng.randint(1, 2),
                   mix(BACKGROUND, LEAF, 0.08))
    return layer


def mid_forest(rng):
    layer = Layer(80, MID_STEP)
    bark = mix(BACKGROUND, OCHRE, 0.22)
    shade = mix(BACKGROUND, OCHRE, 0.13)
    leaves = mix(BACKGROUND, LEAF, 0.30)
    lit = mix(BACKGROUND, LEAF, 0.42)
    for x, girth, lean in ((9, 3, 1), (43, 2, -1)):
        layer.rect(x, 2, girth, GROUND_Y, bark)
        layer.rect(x + girth - 1, 2, 1, GROUND_Y, shade)
        layer.rect(x - 1, GROUND_Y - 1, girth + 2, 2, bark)
        # One branch with its own clump of leaves.
        for i in range(4):
            layer.rect(x + (3 + i if lean > 0 else -1 - i), 9 - i, 1, 1, bark)
        layer.blob(x + (8 if lean > 0 else -6), 5, 4, 1, leaves)
        for dx, dy, rx in ((-4, 1, 6), (4, 0, 7), (0, 3, 5)):
            layer.blob(x + dx, dy, rx, 2, leaves)
        layer.blob(x + 3, 0, 4, 1, lit)
    for x in (26, 63, 74):
        layer.blob(x, GROUND_Y - 1, rng.randint(3, 5), 1, mix(BACKGROUND, LEAF, 0.18))
    # Two hanging vines.
    for x, length in ((30, 9), (68, 7)):
        for y in range(length):
            layer.dot(x + (y // 3) % 2, y, leaves)
        layer.dot(x + 1, length - 2, lit)
    return layer


def ground(rng):
    layer = Layer(160, GROUND_STEP)
    # The path stays darker than the legs so that every step reads.
    soil = mix(BACKGROUND, LEAF, 0.26)
    deep = mix(BACKGROUND, OCHRE, 0.07)
    litter = mix(BACKGROUND, OCHRE, 0.22)
    grass = mix(BACKGROUND, LEAF, 0.40)
    layer.rect(0, GROUND_Y, 160, 1, soil)
    layer.rect(0, GROUND_Y + 1, 160, SCENE_HEIGHT - GROUND_Y - 1, deep)
    for x in range(0, 160, 3):
        layer.dot(x + rng.randint(0, 2), rng.randint(GROUND_Y + 1, SCENE_HEIGHT - 1), litter)
    for x in range(2, 160, 16):
        x += rng.randint(0, 7)
        layer.dot(x, GROUND_Y - 1, grass)
        layer.dot(x + 1, GROUND_Y, grass)
        layer.dot(x + 2, GROUND_Y - 1, grass)
    for x in range(7, 160, 23):
        x += rng.randint(0, 9)
        layer.rect(x, rng.randint(GROUND_Y + 1, SCENE_HEIGHT - 2), 2, 1, mix(OCHRE, BACKGROUND, 0.35))
    for x in range(15, 160, 37):
        layer.dot(x, GROUND_Y + 2, mix(INK, BACKGROUND, 0.6))
    return layer


# (size, left edge, coat, gait phase shift, frame at which it lowers its head)
TEAM = (
    ("big", 14, with_far_leg(COAT), 0, 40),
    ("small", 62, tint(TINTS[0]), 3, 96),
    ("small", 92, tint(TINTS[1]), 6, 12),
    ("small", 122, tint(TINTS[2]), 1, 128),
)
SNIFF_FRAMES = 2 * GAIT


def draw_title(canvas):
    """Centre the title in its band: ink letters over an ochre drop shadow."""
    columns = sum(len(glyph[0]) for glyph in TITLE_GLYPHS) + GLYPH_GAP * (len(TITLE_GLYPHS) - 1)
    left = (WIDTH - columns * FONT_PIXEL_WIDTH) // 2
    lit = []
    for glyph in TITLE_GLYPHS:
        for row, line in enumerate(glyph):
            for column, mark in enumerate(line):
                if mark == "#":
                    x = left + column * FONT_PIXEL_WIDTH
                    lit.extend((x + i, TITLE_TOP + row) for i in range(FONT_PIXEL_WIDTH))
        left += (len(glyph[0]) + GLYPH_GAP) * FONT_PIXEL_WIDTH
    shadow = mix(OCHRE, BACKGROUND, 0.35)
    for x, y in lit:
        canvas[y + 1][x + 1] = shadow
    for x, y in lit:
        canvas[y][x] = INK


def render(frame, layers):
    canvas = [[BACKGROUND] * WIDTH for _ in range(HEIGHT)]
    far, mid, floor = layers
    far.draw(frame, canvas)
    mid.draw(frame, canvas)
    floor.draw(frame, canvas)
    # Falling leaves; behind the animals; one loop moves them back to the start.
    for start_x, start_y, colour in ((38, 2, OCHRE), (104, 11, LEAF), (150, 17, OCHRE)):
        y = (start_y + frame // 5) % 32
        x = (start_x + frame + (frame // 5) % 2 * 2) % WIDTH
        if y < GROUND_Y:
            canvas[TITLE_HEIGHT + y][x] = mix(colour, BACKGROUND, 0.25)
    for size, left, coat, shift, sniff_at in TEAM:
        base = BIG if size == "big" else SMALL
        sniffing = sniff_at <= frame < sniff_at + SNIFF_FRAMES
        grid = to_cells(walk(size, base, (frame + shift) % GAIT, sniffing), coat)
        # The last sprite row stands on the soil line.
        top = TITLE_HEIGHT + GROUND_Y - 7
        for y in range(8):
            for x, key in enumerate(grid[y]):
                if key != ".":
                    canvas[top + y][left + x] = coat[key]
    draw_title(canvas)
    return canvas


def to_rgb(canvas):
    out = bytearray()
    for row in canvas:
        line = b"".join(bytes.fromhex(colour[1:]) * SUB_W for colour in row)
        out += line * SUB_H
    return bytes(out)


def main():
    output = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else OUTPUT
    output.parent.mkdir(parents=True, exist_ok=True)
    rng = random.Random(SEED)
    layers = (far_forest(rng), mid_forest(rng), ground(rng))
    command = [
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "rawvideo", "-pix_fmt", "rgb24",
        "-s", f"{WIDTH * SUB_W}x{HEIGHT * SUB_H}", "-r", str(FPS), "-i", "-",
        "-filter_complex",
        "split[a][b];[a]palettegen=reserve_transparent=1:stats_mode=full[p];"
        "[b][p]paletteuse=dither=none:diff_mode=rectangle",
        "-loop", "0", str(output),
    ]
    frames = b"".join(to_rgb(render(frame, layers)) for frame in range(FRAMES))
    subprocess.run(command, input=frames, check=True)
    print(f"{output}: {FRAMES} frames, {output.stat().st_size} bytes")


if __name__ == "__main__":
    main()

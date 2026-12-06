"""Build the Void janitor sprite frames, strips, labeled sheet and GIF.

All art is authored as a 32x32 character matrix. No anti-aliasing anywhere:
every export uses nearest-neighbour scaling from the 1x matrix.
"""

from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).parent
W = H = 32

PALETTE = {
    ".": None,
    "o": (0x3D, 0x3D, 0x3D, 255),  # permitted 1px outline
    "w": (0xFF, 0xFF, 0xFF, 255),
    "g": (0xB8, 0xB8, 0xB8, 255),
    "p": (0xFF, 0x5C, 0x8A, 255),
    "k": (0x00, 0x00, 0x00, 255),
}
FILLS = set("wgp k".replace(" ", ""))


def blank() -> list[list[str]]:
    return [["." for _ in range(W)] for _ in range(H)]


def put(m: list[list[str]], x: int, y: int, c: str) -> None:
    if 0 <= x < W and 0 <= y < H:
        m[y][x] = c


def rect(m, x0, y0, x1, y1, c):
    for y in range(y0, y1 + 1):
        for x in range(x0, x1 + 1):
            put(m, x, y, c)


def line(m, x0, y0, x1, y1, c):
    """1px Bresenham line, used for the broom handle."""
    dx = abs(x1 - x0)
    dy = -abs(y1 - y0)
    sx = 1 if x0 < x1 else -1
    sy = 1 if y0 < y1 else -1
    err = dx + dy
    while True:
        put(m, x0, y0, c)
        if x0 == x1 and y0 == y1:
            break
        e2 = 2 * err
        if e2 >= dy:
            err += dy
            x0 += sx
        if e2 <= dx:
            err += dx
            y0 += sy


def add_outline(m):
    """Add a clean 1px #3d3d3d ring on transparent pixels touching the sprite."""
    out = [row[:] for row in m]
    for y in range(H):
        for x in range(W):
            if m[y][x] != ".":
                continue
            touches = False
            for nx, ny in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
                if 0 <= nx < W and 0 <= ny < H and m[ny][nx] in FILLS:
                    touches = True
                    break
            if touches:
                out[y][x] = "o"
    return out


def draw_head(m, blink=False):
    # flat white cap
    rect(m, 13, 3, 18, 3, "w")
    rect(m, 12, 4, 19, 4, "w")
    rect(m, 11, 5, 20, 5, "w")
    rect(m, 10, 6, 21, 6, "w")
    rect(m, 8, 7, 21, 7, "g")  # brim + cap band, separates cap from face
    # face
    rect(m, 13, 8, 19, 8, "w")
    rect(m, 12, 9, 20, 13, "w")
    rect(m, 13, 14, 19, 14, "w")
    # eyes
    eye = "g" if blink else "k"
    put(m, 14, 10, eye)
    put(m, 18, 10, eye)
    # small smile
    put(m, 14, 12, "k")
    put(m, 15, 13, "k")
    put(m, 16, 12, "k")
    # neck (grey shadow separates face from white shirt)
    rect(m, 15, 15, 18, 15, "g")


def draw_torso(m):
    rect(m, 12, 16, 20, 16, "w")  # shirt shoulders
    rect(m, 12, 17, 20, 17, "w")
    # pink straps over the shirt
    put(m, 13, 16, "p")
    put(m, 19, 16, "p")
    put(m, 13, 17, "p")
    put(m, 19, 17, "p")
    # bib + overall body
    rect(m, 13, 18, 19, 18, "p")
    rect(m, 12, 19, 20, 24, "p")
    # white shirt showing at the sides of the bib
    for y in range(19, 24):
        put(m, 12, y, "w")
        put(m, 20, y, "w")


def draw_arms(m):
    # front arm reaches down-left to the broom
    rect(m, 10, 17, 11, 18, "w")
    rect(m, 9, 19, 10, 19, "w")
    rect(m, 8, 20, 9, 20, "p")  # pink cuff
    rect(m, 7, 21, 8, 22, "w")  # hand (broom is drawn over this, hand added again)
    # back arm
    rect(m, 21, 17, 22, 19, "w")
    rect(m, 22, 20, 23, 20, "w")
    rect(m, 22, 21, 23, 21, "p")  # pink cuff
    rect(m, 22, 22, 23, 22, "w")


def draw_front_hand(m):
    rect(m, 7, 21, 8, 22, "w")


def draw_legs(m, left_x, right_x, left_shoe_x, right_shoe_x,
              right_lift=0, left_lift=0):
    """Legs are 4px wide. Shoe x is the left edge of a 6px shoe."""
    rect(m, 12, 25, 20, 25, "p")  # hips
    rect(m, left_x, 26, left_x + 3, 28 - left_lift, "p")
    rect(m, right_x, 26, right_x + 3, 28 - right_lift, "p")
    rect(m, left_shoe_x, 28 - left_lift, left_shoe_x + 5, 28 - left_lift, "k")
    rect(m, left_shoe_x, 29 - left_lift, left_shoe_x + 5, 29 - left_lift, "g")
    rect(m, right_shoe_x, 28 - right_lift, right_shoe_x + 5, 28 - right_lift, "k")
    rect(m, right_shoe_x, 29 - right_lift, right_shoe_x + 5, 29 - right_lift, "g")


def draw_broom(m, tip_x, tip_y, top=(9, 15)):
    # long handle, 1px grey + automatic outline
    line(m, top[0], top[1], tip_x, tip_y, "g")
    # bristle head: three widening rows below the tip
    rect(m, tip_x - 1, tip_y + 1, tip_x + 1, tip_y + 1, "g")
    rect(m, tip_x - 2, tip_y + 2, tip_x + 2, tip_y + 2, "g")
    rect(m, tip_x - 3, tip_y + 3, tip_x + 3, tip_y + 3, "g")
    # white binding pixel so the head is not a flat slab
    put(m, tip_x, tip_y + 1, "w")
    # carve bristle teeth into the bottom row (the outline pass fills the gaps)
    for dx in (-2, 0, 2):
        put(m, tip_x + dx, tip_y + 3, ".")


def frame_idle(blink=False):
    m = blank()
    draw_head(m, blink)
    draw_torso(m)
    draw_arms(m)
    draw_legs(m, 12, 17, 9, 17)
    draw_broom(m, 5, 26)
    draw_front_hand(m)
    return add_outline(m)


def frame_walk(i):
    # i = 0..3, contact / passing / contact / passing
    poses = [
        # left_x, right_x, left_shoe, right_shoe, right_lift
        (11, 18, 8, 18, 0),
        (13, 17, 10, 17, 1),
        (18, 11, 18, 8, 0),  # swapped: right leg forward
        (17, 13, 17, 10, 0),
    ]
    left_x, right_x, left_shoe, right_shoe, right_lift = poses[i]
    left_lift = 1 if i == 3 else 0
    m = blank()
    draw_head(m)
    draw_torso(m)
    draw_arms(m)
    draw_legs(m, left_x, right_x, left_shoe, right_shoe,
              right_lift=right_lift, left_lift=left_lift)
    draw_broom(m, 6, 24)
    draw_front_hand(m)
    return add_outline(m)


def frame_sweep(i):
    # 0 broom pulled far left, 1 mid, 2 close to the feet
    m = blank()
    draw_head(m)
    draw_torso(m)
    draw_arms(m)
    draw_legs(m, 12, 17, 9, 17)
    tips = (4, 6, 8)
    draw_broom(m, tips[i], 26)
    draw_front_hand(m)
    return add_outline(m)


FRAMES = [
    ("idle 1", frame_idle(False)),
    ("idle 2", frame_idle(True)),
    ("walk 1", frame_walk(0)),
    ("walk 2", frame_walk(1)),
    ("walk 3", frame_walk(2)),
    ("walk 4", frame_walk(3)),
    ("sweep 1", frame_sweep(0)),
    ("sweep 2", frame_sweep(1)),
    ("sweep 3", frame_sweep(2)),
]


def to_image(m, scale=1):
    img = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    px = img.load()
    for y, row in enumerate(m):
        for x, c in enumerate(row):
            col = PALETTE[c]
            if col is not None:
                px[x, y] = col
    if scale != 1:
        img = img.resize((W * scale, H * scale), Image.NEAREST)
    return img


def strip(indices, scale=1):
    imgs = [to_image(FRAMES[i][1], scale) for i in indices]
    out = Image.new("RGBA", (W * scale * len(imgs), H * scale), (0, 0, 0, 0))
    for n, im in enumerate(imgs):
        out.alpha_composite(im, (n * W * scale, 0))
    return out


def load_font(size):
    for name in ("consola.ttf", "consolab.ttf", "segoeui.ttf"):
        try:
            return ImageFont.truetype(f"C:/Windows/Fonts/{name}", size)
        except OSError:
            continue
    return ImageFont.load_default()


def build_sheet():
    scale = 5
    cell = W * scale
    cols, rows = 4, 3
    gap = 18
    label_w = 92
    margin = 34
    header_h = 92
    row_label_h = 24
    palette_h = 84
    sheet_w = margin * 2 + label_w + cols * cell + (cols - 1) * gap
    sheet_h = (margin + header_h + rows * (row_label_h + cell + gap)
               - gap + palette_h + margin)
    img = Image.new("RGB", (sheet_w, sheet_h), (0, 0, 0))
    d = ImageDraw.Draw(img)
    font_title = load_font(30)
    font_row = load_font(18)
    font_label = load_font(14)
    font_small = load_font(12)

    d.text((margin, margin), "VOID JANITOR", font=font_title, fill=(255, 255, 255))
    d.text((margin, margin + 38), "32 x 32 logical pixels  /  nearest-neighbour x5",
           font=font_small, fill=(184, 184, 184))
    d.text((margin, margin + 56), "9 frames: idle 2  ·  walk 4  ·  sweep 3",
           font=font_small, fill=(184, 184, 184))

    top = margin + header_h
    groups = [
        ("IDLE", [0, 1]),
        ("WALK", [2, 3, 4, 5]),
        ("SWEEP", [6, 7, 8]),
    ]
    for r, (name, indices) in enumerate(groups):
        y = top + r * (row_label_h + cell + gap)
        d.text((margin, y + cell // 2 - 10), name, font=font_row, fill=(255, 92, 138))
        for c in range(cols):
            x = margin + label_w + c * (cell + gap)
            # grid sits behind the art, never on top of it
            cell_bg = Image.new("RGB", (cell, cell), (0, 0, 0))
            cd = ImageDraw.Draw(cell_bg)
            for gx in range(0, cell, 5):
                cd.line((gx, 0, gx, cell - 1), fill=(20, 20, 20))
            for gy in range(0, cell, 5):
                cd.line((0, gy, cell - 1, gy), fill=(20, 20, 20))
            img.paste(cell_bg, (x, y))
            if c < len(indices):
                label, matrix = FRAMES[indices[c]]
                img.paste(to_image(matrix, scale), (x, y), to_image(matrix, scale))
                d.text((x, y + cell + 4), label, font=font_label, fill=(184, 184, 184))
            d.rectangle((x, y, x + cell - 1, y + cell - 1), outline=(66, 66, 66))

    # palette legend
    py = sheet_h - margin - 34
    d.text((margin, py - 26), "PALETTE", font=font_row, fill=(255, 255, 255))
    swatches = [
        ("#000000", "BLACK", (0, 0, 0)),
        ("#ffffff", "WHITE", (255, 255, 255)),
        ("#b8b8b8", "LIGHT GREY", (184, 184, 184)),
        ("#ff5c8a", "PINK", (255, 92, 138)),
        ("#3d3d3d", "OUTLINE", (61, 61, 61)),
    ]
    sx = margin
    for hexv, label, rgb in swatches:
        d.rectangle((sx, py, sx + 28, py + 28), fill=rgb, outline=(80, 80, 80))
        d.text((sx + 36, py + 2), hexv, font=font_small, fill=(184, 184, 184))
        d.text((sx + 36, py + 16), label, font=font_small, fill=(90, 90, 90))
        sx += 148

    img.save(HERE / "janitor-sprite.png")
    return img


def build_gif():
    # 3x mascot on black, looping the action (no 2s entrance pause).
    # Action: 6s walk in, 4.5s sweep, 6s walk back, 0.15s hidden.
    scale = 3
    sprite = 32 * scale
    canvas_w, canvas_h = 480, 150
    ground_y = 138
    fps = 20
    total = int(16.65 * fps)
    frames = []
    for f in range(total):
        t = f / fps
        img = Image.new("RGB", (canvas_w, canvas_h), (0, 0, 0))
        d = ImageDraw.Draw(img)
        # thin ground line, outline grey
        d.line((24, ground_y, canvas_w - 24, ground_y), fill=(61, 61, 61))
        if t < 6:
            prog = t / 6
            x = int(480 - (480 - 48) * prog)
            idx = 2 + (int(t / 0.6) % 4)
            flip = False
        elif t < 10.5:
            local = (t - 6) % 1.5
            x = 48
            idx = 6 + (0 if local < 0.6 else 1 if local < 1.2 else 2)
            flip = False
        elif t < 16.5:
            prog = (t - 10.5) / 6
            x = int(48 + (480 - 48) * prog)
            idx = 2 + (int(t / 0.6) % 4)
            flip = True
        else:
            x = 480
            idx = 0
            flip = False
        if x < canvas_w:
            spr = to_image(FRAMES[idx][1], scale)
            if flip:
                spr = spr.transpose(Image.FLIP_LEFT_RIGHT)
            img.paste(spr, (x, ground_y - sprite + 1), spr)
        frames.append(img)
    frames[0].save(HERE / "janitor.gif", save_all=True, append_images=frames[1:],
                   duration=int(1000 / fps), loop=0, optimize=True)


def main():
    idle = strip([0, 1], 1)
    walk = strip([2, 3, 4, 5], 1)
    sweep = strip([6, 7, 8], 1)
    idle.save(HERE / "janitor-idle.png")
    walk.save(HERE / "janitor-walk.png")
    sweep.save(HERE / "janitor-sweep.png")
    strip(list(range(9)), 1).save(HERE / "janitor-strip.png")

    idle3 = strip([0, 1], 3)
    walk3 = strip([2, 3, 4, 5], 3)
    sweep3 = strip([6, 7, 8], 3)
    idle3.save(HERE / "janitor-idle@3x.png")
    walk3.save(HERE / "janitor-walk@3x.png")
    sweep3.save(HERE / "janitor-sweep@3x.png")

    build_sheet()
    build_gif()
    print("frames:", len(FRAMES))
    print("sprite sheet:", HERE / "janitor-sprite.png")


if __name__ == "__main__":
    main()

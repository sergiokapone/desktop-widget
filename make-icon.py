"""Малює icon.ico (сяйливе кільце-циферблат на темному склі) і копіює його в rs/. Запуск: python make-icon.py [A|B|C]
Усе рахується від точного центра, тож значок симетричний у кожному розмірі; для малих розмірів лінії товщі, а дрібниць немає."""
import io, struct, sys
from pathlib import Path
import numpy as np
from PIL import Image

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
STOPS = {  # кольори кільця за годинниковою стрілкою від 12 години (перший = останній, щоб не було шва)
    "A": ["#22D3EE", "#3B82F6", "#8B5CF6", "#EC4899", "#FB923C", "#22D3EE"],
    "B": ["#5EEAD4", "#22D3EE", "#3B82F6", "#8B5CF6", "#3B82F6", "#22D3EE", "#5EEAD4"],
    "C": ["#FFFFFF", "#FFFFFF"],
}


def rgb(h):
    return np.array([int(h[i:i + 2], 16) for i in (1, 3, 5)], float) / 255


def draw(n, v):
    k = 8 if n > 64 else 16
    m = n * k
    c = (np.arange(m) + 0.5) / m * 2 - 1  # -1..1, центр точно посередині
    x, y = np.meshgrid(c, c)
    px = 2 / n  # один піксель готового значка
    aa = 2 / m
    img = np.zeros((m, m, 4))

    def over(col, a):
        a = np.clip(a, 0, 1)[..., None]
        oa = a + img[..., 3:] * (1 - a)
        img[..., :3] = np.where(oa > 0, (col * a + img[..., :3] * img[..., 3:] * (1 - a)) / np.maximum(oa, 1e-9), 0)
        img[..., 3:] = oa

    cover = lambda d: 0.5 - d / aa  # відстань до краю -> покриття

    # тло: суперовал
    body = (np.abs(x) ** 5 + np.abs(y) ** 5) ** 0.2 - 1
    t = np.clip((x + y + 2) / 4, 0, 1)[..., None]
    lo, hi = (("#6366F1", "#0EA5E9") if v == "C" else ("#243049", "#0B101C"))
    over(rgb(lo) * (1 - t) + rgb(hi) * t, cover(body))
    if n >= 32:  # тонкий світлий кант, як на картках віджета
        rim = np.clip(1 - np.abs(body + 0.012) / 0.014, 0, 1)
        over(np.ones(3), rim * 0.22 * (1 - t[..., 0]) * (body < 0))

    r, ang = np.hypot(x, y), np.arctan2(x, -y) % (2 * np.pi) / (2 * np.pi)
    st = np.array([rgb(h) for h in STOPS[v]])
    p = ang * (len(st) - 1)
    i = np.minimum(p.astype(int), len(st) - 2)
    ring = st[i] + (st[i + 1] - st[i]) * (p - i)[..., None]
    w = max(0.13, 1.9 * px)
    # край кільця - рівно по межі пікселя
    out = 1 - max(1, round(0.17 / px)) * px
    mid = out - w / 2
    if n >= 32:
        over(ring, np.exp(-((r - mid) / 0.15) ** 2) * 0.42 * (body < 0))  # сяйво
    over(ring, cover(np.abs(r - mid) - w / 2))

    def hand(deg, ln, hw):
        a = np.radians(deg)
        ux, uy = np.sin(a), -np.cos(a)
        s = np.clip(x * ux + y * uy, 0, ln)
        over(np.ones(3), cover(np.hypot(x - s * ux, y - s * uy) - hw))

    hw = max(0.05, 0.8 * px)
    inner = out - w
    hand(-60, inner * (0.62 if n >= 32 else 0.68), hw * (1.15 if n >= 32 else 1))
    hand(60, inner * (0.80 if n >= 32 else 0.68), hw)
    if n >= 48:
        over(rgb("#FB923C") if v == "A" else rgb("#22D3EE"), cover(r - 0.085))
        over(rgb("#0B101C"), cover(r - 0.035))

    pm = img.copy()
    pm[..., :3] *= pm[..., 3:]
    pm = pm.reshape(n, k, n, k, 4).mean((1, 3))
    pm[..., :3] = np.where(pm[..., 3:] > 0, pm[..., :3] / np.maximum(pm[..., 3:], 1e-9), 0)
    return Image.fromarray((pm * 255).round().clip(0, 255).astype("uint8"), "RGBA")


def ico(v):
    head, data = b"", b""
    for n in SIZES:
        b = io.BytesIO()
        draw(n, v).save(b, "PNG")
        head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, b.tell(), 6 + 16 * len(SIZES) + len(data))
        data += b.getvalue()
    return struct.pack("<HHH", 0, 1, len(SIZES)) + head + data


if __name__ == "__main__":
    here = Path(__file__).resolve().parent
    b = ico(sys.argv[1] if len(sys.argv) > 1 else "A")
    for f in (here / "icon.ico", here / "rs" / "icon.ico"):
        f.write_bytes(b)
    print("icon.ico:", len(b), "байтів,", ", ".join(map(str, SIZES)), "px")

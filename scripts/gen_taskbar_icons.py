#!/usr/bin/env python3
"""生成任务栏缩略图按钮图标（白色图形 + 透明背景）。

纯标准库实现（zlib 手写 PNG），不依赖 Pillow。
矢量形状按 4x 超采样求覆盖度，得到边缘平滑的 32x32 RGBA 图标。

用法：python scripts/gen_taskbar_icons.py
输出：src-tauri/icons/taskbar/{prev,play,pause,next}.png
"""

import os
import struct
import zlib

SIZE = 32
SS = 4  # 超采样倍数


def write_png(path, pixels):
    """pixels: list[list[(r,g,b,a)]]"""
    raw = bytearray()
    for row in pixels:
        raw.append(0)  # filter: none
        for r, g, b, a in row:
            raw += bytes((r, g, b, a))

    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def point_in_triangle(px, py, a, b, c):
    def sign(p1, p2, p3):
        return (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])

    d1 = sign((px, py), a, b)
    d2 = sign((px, py), b, c)
    d3 = sign((px, py), c, a)
    has_neg = d1 < 0 or d2 < 0 or d3 < 0
    has_pos = d1 > 0 or d2 > 0 or d3 > 0
    return not (has_neg and has_pos)


def rect(x0, y0, x1, y1):
    return lambda px, py: x0 <= px <= x1 and y0 <= py <= y1


def tri(a, b, c):
    return lambda px, py: point_in_triangle(px, py, a, b, c)


def render(inside, path):
    rows = []
    for y in range(SIZE):
        row = []
        for x in range(SIZE):
            hits = 0
            for sy in range(SS):
                for sx in range(SS):
                    px = x + (sx + 0.5) / SS
                    py = y + (sy + 0.5) / SS
                    if inside(px, py):
                        hits += 1
            alpha = int(round(255 * hits / (SS * SS)))
            row.append((255, 255, 255, alpha))
        rows.append(row)
    write_png(path, rows)


def main():
    out_dir = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "src-tauri", "icons", "taskbar")
    os.makedirs(out_dir, exist_ok=True)

    # 上一首：左侧竖条 + 指向左的三角
    prev_shape = lambda px, py: rect(5.0, 5.0, 9.5, 27.0)(px, py) or tri((27.0, 4.0), (27.0, 28.0), (10.0, 16.0))(px, py)
    # 下一首：右侧竖条 + 指向右的三角
    next_shape = lambda px, py: rect(22.5, 5.0, 27.0, 27.0)(px, py) or tri((5.0, 4.0), (5.0, 28.0), (22.0, 16.0))(px, py)
    # 播放：指向右的三角
    play_shape = lambda px, py: tri((7.0, 3.5), (7.0, 28.5), (28.0, 16.0))(px, py)
    # 暂停：两条竖条
    pause_shape = lambda px, py: rect(8.0, 4.5, 13.5, 27.5)(px, py) or rect(18.5, 4.5, 24.0, 27.5)(px, py)

    for name, shape in (("prev", prev_shape), ("play", play_shape), ("pause", pause_shape), ("next", next_shape)):
        render(shape, os.path.join(out_dir, f"{name}.png"))
        print("wrote", os.path.join(out_dir, f"{name}.png"))


if __name__ == "__main__":
    main()

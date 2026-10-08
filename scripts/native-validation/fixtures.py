#!/usr/bin/env python3
"""Genera imágenes sintéticas para la validación nativa de la biblioteca.

Uso: fixtures.py <directorio-de-fondos> <directorio-de-importación> [cantidad]

Los fondos se escriben con el formato heredado (`<id>-<nombre>.<ext>`) y sin
miniaturas, para medir la migración del primer listado. Nunca se apunta a la
biblioteca personal: el llamador usa un XDG_DATA_HOME temporal.
"""

import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

FIELD = {"cuadrado": (0, 160, 0), "vertical": (0, 160, 200), "panoramica": (120, 0, 200)}
BAND = (220, 0, 0)
CIRCLE = (0, 0, 255)


def cover_pattern(name: str, width: int, height: int) -> Image.Image:
    """Campo de color con bandas rojas en la zona que el cover 16:9 recorta."""
    image = Image.new("RGB", (width, height), FIELD[name])
    draw = ImageDraw.Draw(image)
    if width / height > 16 / 9:
        kept = round(height * 16 / 9)
        band = (width - kept) // 2 - 30
        draw.rectangle((0, 0, band, height), fill=BAND)
        draw.rectangle((width - band, 0, width, height), fill=BAND)
    else:
        kept = round(width * 9 / 16)
        band = (height - kept) // 2 - 30
        draw.rectangle((0, 0, width, band), fill=BAND)
        draw.rectangle((0, height - band, width, height), fill=BAND)
    radius = min(width, height, kept) // 4
    center = (width // 2, height // 2)
    draw.ellipse((center[0] - radius, center[1] - radius, center[0] + radius, center[1] + radius), fill=CIRCLE)
    return image


def photo_like(seed: int, width: int, height: int) -> Image.Image:
    rng = np.random.default_rng(seed)
    x = np.linspace(0, 1, width, dtype=np.float32)
    y = np.linspace(0, 1, height, dtype=np.float32)[:, None]
    base = rng.uniform(0, 255, 3).astype(np.float32)
    phase = rng.uniform(0, 6.28, 3).astype(np.float32)
    channels = [
        base[c] * 0.5 + 60 * np.sin(6 * x + phase[c]) + 60 * np.cos(5 * y + phase[c])
        for c in range(3)
    ]
    rgb = np.stack(channels, axis=-1) + rng.normal(0, 6, (height, width, 1)).astype(np.float32)
    return Image.fromarray(np.clip(rgb, 0, 255).astype(np.uint8))


def main() -> None:
    backgrounds = Path(sys.argv[1])
    imports = Path(sys.argv[2])
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 200
    backgrounds.mkdir(parents=True, exist_ok=True)
    imports.mkdir(parents=True, exist_ok=True)

    cover_pattern("cuadrado", 2000, 2000).save(backgrounds / "1700000000003-cuadrado.png")
    cover_pattern("vertical", 1000, 4000).save(backgrounds / "1700000000002-vertical.png")
    cover_pattern("panoramica", 4000, 1000).save(backgrounds / "1700000000001-panoramica.png")

    sizes = [(3840, 2160, "jpg")] * 6 + [(1920, 1080, "jpg")] * 3 + [(2560, 1440, "png"), (1920, 1080, "webp")]
    for index in range(count - 3):
        width, height, extension = sizes[index % len(sizes)]
        image = photo_like(index, width, height)
        path = backgrounds / f"{1600000000000 + index}-biblioteca_{index:03}.{extension}"
        if extension == "jpg":
            image.save(path, quality=88)
        elif extension == "webp":
            image.save(path, quality=85)
        else:
            image.save(path, compress_level=6)

    photo_like(1001, 1600, 900).save(imports / "fondo con espacios ñandú.png")
    photo_like(1002, 1920, 1080).save(imports / "foto café.jpg", quality=90)
    photo_like(1003, 1280, 720).save(imports / "textura árbol.webp", quality=85)
    (imports / "corrupta.png").write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(range(256)) * 64)
    noise = np.random.default_rng(7).integers(0, 255, (2600, 2600, 3), dtype=np.uint8)
    Image.fromarray(noise).save(imports / "enorme.png", compress_level=1)


if __name__ == "__main__":
    main()

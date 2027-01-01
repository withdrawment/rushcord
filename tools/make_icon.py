"""Generates the Rushcord application icon (assets/icon.ico + icon.png)."""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(exist_ok=True)

S = 2048
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# Rounded-square background with a diagonal blue -> violet gradient.
grad = Image.new("RGBA", (S, S), (0, 0, 0, 0))
gp = grad.load()
for y in range(S):
    for x in range(S):
        t = (x * 0.35 + y * 0.65) / (S - 1)
        t = max(0.0, min(1.0, t))
        # #7380FF -> #5865F2 -> #4A3BE0
        if t < 0.55:
            k = t / 0.55
            r = int(115 + (88 - 115) * k)
            g = int(128 + (101 - 128) * k)
            b = int(255 + (242 - 255) * k)
        else:
            k = (t - 0.55) / 0.45
            r = int(88 + (74 - 88) * k)
            g = int(101 + (59 - 101) * k)
            b = int(242 + (224 - 242) * k)
        gp[x, y] = (r, g, b, 255)

mask = Image.new("L", (S, S), 0)
md = ImageDraw.Draw(mask)
pad = 96
md.rounded_rectangle((pad, pad, S - pad, S - pad), radius=400, fill=255)
img.paste(grad, (0, 0), mask)

# Subtle inner top highlight and outer border.
d = ImageDraw.Draw(img)
d.rounded_rectangle((pad + 6, pad + 6, S - pad - 6, S - pad - 6), radius=396,
                    outline=(255, 255, 255, 42), width=14)
d.rounded_rectangle((pad, pad, S - pad, S - pad), radius=400,
                    outline=(18, 16, 60, 90), width=10)

# Lightning bolt, centered.
bolt = [
    (1180, 300),
    (545, 1130),
    (930, 1130),
    (770, 1748),
    (1465, 845),
    (1070, 845),
    (1265, 300),
]

# Soft glow behind the bolt.
glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
gd = ImageDraw.Draw(glow)
gd.polygon(bolt, fill=(180, 200, 255, 150))
glow = glow.filter(ImageFilter.GaussianBlur(70))
img = Image.alpha_composite(img, Image.composite(glow, Image.new("RGBA", (S, S), (0, 0, 0, 0)), mask))

# Shadow under the bolt.
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sd = ImageDraw.Draw(shadow)
sd.polygon([(x + 22, y + 34) for x, y in bolt], fill=(20, 16, 90, 150))
shadow = shadow.filter(ImageFilter.GaussianBlur(26))
img = Image.alpha_composite(img, Image.composite(shadow, Image.new("RGBA", (S, S), (0, 0, 0, 0)), mask))

d = ImageDraw.Draw(img)
d.polygon(bolt, fill=(255, 255, 255, 255))
# Inner cool highlight along the upper-left edge for a little depth.
d.line([(1180, 300), (545, 1130)], fill=(225, 232, 255, 230), width=18, joint="curve")

# Clip everything to the rounded square (the glow should not leak outside).
clipped = Image.new("RGBA", (S, S), (0, 0, 0, 0))
clipped.paste(img, (0, 0), mask)
final = clipped.resize((512, 512), Image.LANCZOS)
final.save(ASSETS / "icon.png")

final.resize((256, 256), Image.LANCZOS).save(
    ASSETS / "icon.ico",
    format="ICO",
    sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)],
)
print("Wrote", ASSETS / "icon.ico", "and", ASSETS / "icon.png")

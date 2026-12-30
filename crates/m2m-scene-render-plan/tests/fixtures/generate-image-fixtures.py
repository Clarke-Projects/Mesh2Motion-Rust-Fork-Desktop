"""Tiny synthetic channel/refusal fixtures, generated once and checked in."""
from pathlib import Path
from PIL import Image

out = Path(__file__).parent
for mode, pixels, name in [
    ("L", [0, 64, 128, 255], "gray.png"),
    ("LA", [(10, 0), (64, 1), (128, 127), (255,255)], "gray-alpha.png"),
    ("RGB", [(0,1,2), (64,10,20), (128,70,80), (255,80,40)], "rgb.png"),
    ("RGBA", [(0,1,2,0), (64,10,20,1), (128,70,80,127), (255,80,40,255)], "rgba.png"),
    ("1", [0, 255, 0, 255], "one-bit.png"),
    ("I;16", [0, 256, 4096, 65535], "16bit.png"),
]:
    im = Image.new(mode, (2,2))
    im.putdata(pixels)
    im.save(out/name)
im = Image.new("P", (2,2))
im.putpalette([255,0,0,0,255,0,0,0,255,255,255,0] + [0]*756)
im.putdata([0,1,2,3])
im.save(out/"palette-alpha.png", transparency=bytes([0,1,127,255]), bits=2)
im = Image.new("RGBA",(2,2),(255,0,0,255))
im.save(out/"animated.png",save_all=True,append_images=[Image.new("RGBA",(2,2),(0,255,0,255))],duration=100,loop=0)
Image.new("L",(2,2),100).save(out/"gray.jpg",quality=95)
Image.new("CMYK",(2,2),(1,2,3,4)).save(out/"cmyk.jpg",quality=95)
im = Image.new("RGBA", (5,3))
im.putdata([(255 if x == 2 else 0, 0, 255, 255 if x == 2 else 0) for y in range(3) for x in range(5)])
im.save(out/"npot-mip.png")
